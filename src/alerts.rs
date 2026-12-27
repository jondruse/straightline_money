//! What is worth telling people: spending over budget, large charges, upcoming bills and
//! changes in subscriptions. `check` finds them, and `send` takes them where people want them.

use anyhow::Result;
use jiff::{ToSpan, civil::Date};
use sqlx::{FromRow, SqlitePool};

use crate::{
    accounts,
    budget::{self, Books, Part},
    money::Money,
    now,
    recurring::{self, Flag, Item, Kind},
    transactions::FLOW,
    ui,
};

/// How far back a charge can be and still be news.
const CHARGE_DAYS: i64 = 7;
const KEEP_SECONDS: i64 = 400 * 86_400;

#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct Settings {
    pub over_budget: bool,
    pub large: bool,
    /// In the main currency.
    pub large_from: i64,
    pub bills: bool,
    pub bills_days: i64,
    pub changes: bool,
}

pub async fn settings(db: &SqlitePool) -> sqlx::Result<Settings> {
    sqlx::query_as(
        "SELECT over_budget, large, large_from, bills, bills_days, changes FROM alert_settings",
    )
    .fetch_one(db)
    .await
}

pub async fn save_settings(db: &SqlitePool, new: &Settings) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE alert_settings SET over_budget = ?, large = ?, large_from = ?, bills = ?,
             bills_days = ?, changes = ?",
    )
    .bind(new.over_budget)
    .bind(new.large)
    .bind(new.large_from)
    .bind(new.bills)
    .bind(new.bills_days)
    .bind(new.changes)
    .execute(db)
    .await?;
    Ok(())
}

#[derive(Clone, Debug, FromRow)]
pub struct Alert {
    pub id: i64,
    pub kind: String,
    pub title: String,
    pub body: String,
    pub path: String,
    pub created_at: i64,
}

impl Alert {
    pub fn icon(&self) -> &'static str {
        match self.kind.as_str() {
            "over_budget" => "budget",
            "large" => "alert",
            "bill" => "calendar",
            _ => "repeat",
        }
    }
}

/// The latest ones, newest first.
pub async fn recent(db: &SqlitePool, most: i64) -> sqlx::Result<Vec<Alert>> {
    sqlx::query_as(
        "SELECT id, kind, title, body, path, created_at FROM alerts
         ORDER BY created_at DESC, id DESC LIMIT ?",
    )
    .bind(most)
    .fetch_all(db)
    .await
}

struct Found {
    key: String,
    kind: &'static str,
    title: String,
    body: String,
    path: String,
}

/// Whether new alerts go out, or are only kept to look at.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tell {
    Everyone,
    /// For what was already so before someone chose to hear about it.
    Nobody,
}

/// Finds what is new, and returns how much that is.
pub async fn check(db: &SqlitePool, today: Date, tell: Tell) -> Result<usize> {
    let settings = settings(db).await?;
    let mut found = Vec::new();
    if settings.over_budget {
        over_budget(
            &Books::load(db, today).await?.month(budget::first(today)),
            &mut found,
        );
    }
    if settings.large {
        large(db, today, settings.large_from, &mut found).await?;
    }
    if settings.bills || settings.changes {
        for item in recurring::load(db).await? {
            if settings.bills {
                bills(&item, today, settings.bills_days, &mut found);
            }
            if settings.changes {
                changes(&item, today, &mut found);
            }
        }
    }
    let mut new = 0;
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    for one in found {
        let id: Option<i64> = sqlx::query_scalar(
            "INSERT INTO alerts (key, kind, title, body, path, created_at)
             VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT (key) DO NOTHING RETURNING id",
        )
        .bind(&one.key)
        .bind(one.kind)
        .bind(&one.title)
        .bind(&one.body)
        .bind(&one.path)
        .bind(now())
        .fetch_optional(&mut *tx)
        .await?;
        let Some(id) = id else { continue };
        new += 1;
        if tell == Tell::Everyone {
            sqlx::query(
                "INSERT INTO alert_sends (destination_id, alert_id)
                 SELECT id, ? FROM alert_destinations",
            )
            .bind(id)
            .execute(&mut *tx)
            .await?;
        }
    }
    sqlx::query("DELETE FROM alerts WHERE created_at < ?")
        .bind(now() - KEEP_SECONDS)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(new)
}

/// "December 28", for days near today.
fn on(day: Date) -> String {
    day.strftime("%B %-d").to_string()
}

fn over_budget(budget: &budget::Budget, found: &mut Vec<Found>) {
    let month = budget.month.strftime("%Y-%m");
    let mut add = |key: String, what: &str, sums: budget::Sums| {
        if sums.planned <= 0 || sums.remaining() >= 0 {
            return;
        }
        let words = |minor: i64| ui::whole(budget.money(minor));
        found.push(Found {
            // A new amount is a new promise, so going over that one is news again.
            key: format!("over:{month}:{key}:{}", sums.planned),
            kind: "over_budget",
            title: format!("{what} is over budget"),
            body: format!(
                "{} spent of {} for {}.",
                words(sums.spent),
                words(sums.planned),
                budget.month.strftime("%B")
            ),
            path: format!("/budget?month={month}"),
        });
    };
    add(
        "flexible".into(),
        "Flexible spending",
        budget.sums(Part::Flexible),
    );
    for line in &budget.occasional {
        add(
            line.category.id.to_string(),
            &line.category.name,
            line.sums(),
        );
    }
}

/// Large charges, except from bills and subscriptions that are already known.
async fn large(db: &SqlitePool, today: Date, from: i64, found: &mut Vec<Found>) -> Result<()> {
    let currency = accounts::main_currency(db).await?;
    let mut query = sqlx::QueryBuilder::<sqlx::Sqlite>::new(
        "SELECT t.id, t.day, t.description, t.amount, a.name, ",
    );
    query.push(FLOW).push(
        " AS flow FROM transactions t JOIN accounts a ON a.id = t.account_id
         LEFT JOIN categories c ON c.id = t.category_id
         WHERE a.tracked = 1 AND t.gone_at IS NULL AND flow = 'out'
             AND NOT EXISTS (SELECT 1 FROM recurring WHERE id = t.recurring_id
                 AND state = 'active') AND t.currency = ",
    );
    query
        .push_bind(currency.code().to_owned())
        .push(" AND t.amount <= ")
        .push_bind(-from)
        .push(" AND t.day >= ")
        .push_bind(today.saturating_sub(CHARGE_DAYS.days()).to_string())
        .push(" ORDER BY t.day, t.id");
    let rows: Vec<(i64, String, String, i64, String)> =
        query.build_query_as().fetch_all(db).await?;
    for (id, day, payee, amount, account) in rows {
        let amount = Money::new(amount, currency).size();
        found.push(Found {
            key: format!("large:{id}"),
            kind: "large",
            title: format!("Large charge: {amount}"),
            body: format!("{payee}, on {} from {account}.", on(day.parse()?)),
            path: format!("/transactions/{id}"),
        });
    }
    Ok(())
}

fn bills(item: &Item, today: Date, days: i64, found: &mut Vec<Found>) {
    if item.kind != Kind::Bill || !item.is_active() {
        return;
    }
    let about = if item.varies() { "About " } else { "" };
    let from = item.account.as_ref();
    let from = from.map_or(String::new(), |(_, name)| format!(" from {name}"));
    for day in item.due(today, today.saturating_add(days.days())) {
        found.push(Found {
            key: format!("bill:{}:{day}", item.id),
            kind: "bill",
            title: format!("{} is due on {}", item.name, on(day)),
            body: format!("{about}{}{from}.", item.amount()),
            path: format!("/subscriptions/{}", item.id),
        });
    }
}

fn changes(item: &Item, today: Date, found: &mut Vec<Found>) {
    for flag in item.flags(today) {
        let (name, day) = (&item.name, on(flag.day()));
        let price = item.amount();
        let (title, body) = match flag {
            Flag::WentUp { from, to, .. } => (
                format!("{name} went up"),
                format!("{} to {}, on {day}.", item.money(from), item.money(to)),
            ),
            Flag::New { .. } => (
                format!("New: {name}"),
                format!(
                    "{price} {}, since {day}.",
                    item.every.label().to_lowercase()
                ),
            ),
            Flag::Missed { .. } => (
                format!("{name} hasn’t charged"),
                format!("It was expected on {day}."),
            ),
            Flag::StillCharged { cents, .. } => (
                format!("{name} still charges you"),
                format!("{} on {day}, after you cancelled.", item.money(cents)),
            ),
            Flag::TrialEnds { .. } => (
                format!("Free trial of {name} ends"),
                format!("It ends on {day}."),
            ),
            Flag::Renews { .. } => (
                format!("{name} renews on {day}"),
                format!("{price} for another year."),
            ),
        };
        found.push(Found {
            key: format!("change:{}:{}:{}", item.id, flag.name(), flag.day()),
            kind: "change",
            title,
            body,
            path: format!("/subscriptions/{}", item.id),
        });
    }
}
