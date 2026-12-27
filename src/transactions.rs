//! The list of transactions, what they add up to, and what people decide about them.

use anyhow::{Context, Result};
use jiff::civil::Date;
use serde::Deserialize;
use sqlx::{QueryBuilder, Row, Sqlite, SqlitePool, sqlite::SqliteRow};

use crate::{
    categories,
    money::{Currency, Money},
    recurring, transfers,
};

/// Whether a transaction `t` in account `a` with category `c` is spending ('out'), income
/// ('in') or neither. This is the only place that decides it.
///
/// A refund in a spending category lowers spending. A loan's own entries don't count, because
/// the payment from checking already does.
pub const FLOW: &str = "CASE
    WHEN t.is_transfer = 1 OR a.kind IN ('loan', 'mortgage', 'property') THEN NULL
    WHEN c.kind = 'income' OR (c.id IS NULL AND t.amount > 0) THEN 'in'
    ELSE 'out' END";

const FROM: &str = " FROM transactions t JOIN accounts a ON a.id = t.account_id
    LEFT JOIN categories c ON c.id = t.category_id
    WHERE a.tracked = 1 AND t.gone_at IS NULL";

pub const PER_PAGE: usize = 50;

/// What to show, as it is in the address bar.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Filter {
    pub q: String,
    pub account: String,
    /// A category's ID, or "none", or "transfer".
    pub category: String,
    /// Such as 2026-12.
    pub month: String,
    pub page: String,
}

impl Filter {
    pub fn is_empty(&self) -> bool {
        [&self.q, &self.account, &self.category, &self.month]
            .iter()
            .all(|f| f.trim().is_empty())
    }

    /// Counts from 0.
    pub fn page(&self) -> usize {
        self.page.parse::<usize>().unwrap_or(1).clamp(1, 1_000_000) - 1
    }

    fn push(&self, query: &mut QueryBuilder<Sqlite>) {
        query.push(FROM);
        let words = self.q.trim();
        if !words.is_empty() {
            query.push(" AND (instr(lower(t.description), lower(");
            query.push_bind(words.to_owned()).push(")) > 0");
            // 84.12 finds that amount, in or out.
            let number = words.replace(['$', ','], "");
            if let Ok(money) = Money::parse(&number, Currency::USD) {
                query.push(" OR abs(t.amount) = ");
                query.push_bind(money.minor.saturating_abs());
            }
            query.push(")");
        }
        if !self.account.is_empty() {
            query.push(" AND t.account_id = ");
            query.push_bind(self.account.parse::<i64>().unwrap_or(-1));
        }
        match self.category.as_str() {
            "" => {}
            "transfer" => {
                query.push(" AND t.is_transfer = 1");
            }
            "none" => {
                query
                    .push(" AND c.id IS NULL AND ")
                    .push(FLOW)
                    .push(" IS NOT NULL");
            }
            id => {
                query.push(" AND t.is_transfer = 0 AND c.id = ");
                query.push_bind(id.parse::<i64>().unwrap_or(-1));
            }
        }
        if !self.month.is_empty() {
            query
                .push(" AND substr(t.day, 1, 7) = ")
                .push_bind(self.month.clone());
        }
    }
}

pub struct Transaction {
    pub id: i64,
    pub day: Date,
    pub description: String,
    pub amount: Money,
    pub pending: bool,
    pub account: String,
    pub category: Option<Chosen>,
    pub by_person: bool,
    pub is_transfer: bool,
    /// The account at the other end of a transfer.
    pub other_account: Option<String>,
    /// Whether it is spending or income.
    pub counts: bool,
    /// The loan that it pays, and whether its recurring payment decides that.
    pub loan: Option<i64>,
    pub loan_is_regular: bool,
}

pub struct Chosen {
    pub id: i64,
    pub name: String,
    pub look: String,
}

const COLUMNS: &str = "SELECT t.id, t.day, t.description, t.amount, t.currency, t.pending,
    a.name AS account, c.id AS category_id, c.name AS category, c.look, t.category_by,
    t.is_transfer, t.loan_id, (SELECT recurring.loan_id FROM recurring
        WHERE recurring.id = t.recurring_id) AS regular_loan_id, (SELECT accounts.name FROM transactions o JOIN accounts
        ON accounts.id = o.account_id WHERE o.id = t.transfer_with) AS other_account, ";

impl Transaction {
    fn read(row: &SqliteRow) -> Result<Self> {
        let currency: Currency = row.try_get::<String, _>("currency")?.parse()?;
        let category = match row.try_get::<Option<i64>, _>("category_id")? {
            Some(id) => Some(Chosen {
                id,
                name: row.try_get("category")?,
                look: row.try_get("look")?,
            }),
            None => None,
        };
        let regular_loan: Option<i64> = row.try_get("regular_loan_id")?;
        let loan: Option<i64> = row.try_get("loan_id")?;
        Ok(Self {
            loan: regular_loan.or(loan),
            loan_is_regular: regular_loan.is_some(),
            id: row.try_get("id")?,
            day: row
                .try_get::<String, _>("day")?
                .parse()
                .context("a day can't be read")?,
            description: row.try_get("description")?,
            amount: Money::new(row.try_get("amount")?, currency),
            pending: row.try_get("pending")?,
            account: row.try_get("account")?,
            category,
            by_person: row.try_get::<Option<String>, _>("category_by")?.as_deref()
                == Some("person"),
            is_transfer: row.try_get("is_transfer")?,
            other_account: row.try_get("other_account")?,
            counts: row.try_get::<Option<String>, _>("flow")?.is_some(),
        })
    }

    /// "Everyday Checking", or "Everyday Checking to Joint Savings".
    pub fn place(&self) -> String {
        match &self.other_account {
            Some(other) if self.amount.minor < 0 => format!("{} to {other}", self.account),
            Some(other) => format!("{other} to {}", self.account),
            None => self.account.clone(),
        }
    }

    /// Purchases have no sign, and money that comes in has a plus.
    pub fn amount_words(&self) -> String {
        if self.amount.minor > 0 {
            format!("+{}", self.amount)
        } else {
            self.amount.to_string().trim_start_matches('−').to_owned()
        }
    }

    pub fn came_in(&self) -> bool {
        self.counts && self.amount.minor > 0
    }

    pub fn needs_category(&self) -> bool {
        self.counts && self.category.is_none()
    }

    pub fn look(&self) -> &str {
        match &self.category {
            _ if self.is_transfer => "transfer",
            Some(category) => &category.look,
            None => "none",
        }
    }

    /// The value of the category choice in a form.
    pub fn choice(&self) -> String {
        match &self.category {
            _ if self.is_transfer => "transfer".into(),
            Some(category) => category.id.to_string(),
            None => "none".into(),
        }
    }
}

/// One page of the list, newest first.
pub async fn list(db: &SqlitePool, filter: &Filter) -> Result<Vec<Transaction>> {
    let mut query = QueryBuilder::new(COLUMNS);
    query.push(FLOW).push(" AS flow");
    filter.push(&mut query);
    query.push(" ORDER BY t.day DESC, t.id DESC LIMIT ");
    query.push_bind(PER_PAGE as i64).push(" OFFSET ");
    query.push_bind((filter.page() * PER_PAGE) as i64);
    let rows = query.build().fetch_all(db).await?;
    rows.iter().map(Transaction::read).collect()
}

pub async fn find(db: &SqlitePool, id: i64) -> Result<Option<Transaction>> {
    let mut query = QueryBuilder::new(COLUMNS);
    query.push(FLOW).push(" AS flow").push(FROM);
    query.push(" AND t.id = ").push_bind(id);
    let row = query.build().fetch_optional(db).await?;
    row.as_ref().map(Transaction::read).transpose()
}

/// What a list adds up to, in one currency.
pub struct Totals {
    pub spent: Money,
    pub came_in: Money,
}

/// Returns how many transactions there are, how many of them are transfers, and the totals.
pub async fn totals(db: &SqlitePool, filter: &Filter) -> Result<(usize, usize, Vec<Totals>)> {
    let mut query = QueryBuilder::new("SELECT t.currency, COUNT(*), SUM(t.is_transfer)");
    for flow in ["out", "in"] {
        query
            .push(", COALESCE(SUM(CASE WHEN ")
            .push(FLOW)
            .push(" = ");
        query.push_bind(flow).push(" THEN t.amount END), 0)");
    }
    filter.push(&mut query);
    query.push(" GROUP BY t.currency ORDER BY COUNT(*) DESC");
    let rows: Vec<(String, i64, i64, i64, i64)> = query.build_query_as().fetch_all(db).await?;
    let (mut count, mut transfers, mut totals) = (0, 0, Vec::new());
    for (code, n, moved, out, into) in rows {
        let currency = code.parse()?;
        count += n as usize;
        transfers += moved as usize;
        totals.push(Totals {
            spent: Money::new(-out, currency),
            came_in: Money::new(into, currency),
        });
    }
    Ok((count, transfers, totals))
}

/// The months that have transactions, newest first, such as 2026-12.
pub async fn months(db: &SqlitePool) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar(
        "SELECT DISTINCT substr(day, 1, 7) FROM transactions
         WHERE gone_at IS NULL ORDER BY 1 DESC",
    )
    .fetch_all(db)
    .await
}

/// What a person can decide about a transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Category(i64),
    NoCategory,
    Transfer,
}

impl Decision {
    pub fn read(text: &str) -> Option<Self> {
        match text {
            "none" => Some(Self::NoCategory),
            "transfer" => Some(Self::Transfer),
            id => id.parse().ok().map(Self::Category),
        }
    }
}

/// Saves a person's decision, which nothing automatic changes afterwards.
/// Returns false if the transaction or the category isn't there.
pub async fn decide(db: &SqlitePool, id: i64, decision: Decision) -> sqlx::Result<bool> {
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    let category = match decision {
        Decision::Transfer => {
            transfers::mark(&mut tx, id).await?;
            recurring::refresh(&mut tx).await?;
            tx.commit().await?;
            return Ok(true);
        }
        Decision::Category(category) if !categories::exists(&mut tx, category).await? => {
            return Ok(false);
        }
        Decision::Category(category) => Some(category),
        Decision::NoCategory => None,
    };
    transfers::unmark(&mut tx, id).await?;
    let changed =
        sqlx::query("UPDATE transactions SET category_id = ?, category_by = 'person' WHERE id = ?")
            .bind(category)
            .bind(id)
            .execute(&mut *tx)
            .await?;
    // The other half of a former transfer may belong to a different one.
    transfers::find(&mut tx).await?;
    recurring::refresh(&mut tx).await?;
    tx.commit().await?;
    Ok(changed.rows_affected() > 0)
}

/// How many other transactions a rule with this text would give a different category.
pub async fn would_change(db: &SqlitePool, text: &str, category_id: i64) -> sqlx::Result<i64> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM transactions
         WHERE gone_at IS NULL AND instr(lower(description), lower(?)) > 0 AND category_by IS NOT 'person'
             AND is_transfer = 0 AND category_id IS NOT ?",
    )
    .bind(text)
    .bind(category_id)
    .fetch_one(db)
    .await
}
