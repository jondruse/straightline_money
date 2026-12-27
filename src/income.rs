//! The money that came in during each pay period. The amounts are the same as in the plan.

use anyhow::Result;
use jiff::civil::Date;
use sqlx::{QueryBuilder, Sqlite, SqlitePool};

use crate::{
    money::Money,
    plan::{Plan, sounds_like_saving},
    transactions::{self, Decision, FLOW},
};

/// Why money that came in isn't income.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    /// A person said so.
    Transfer,
    /// It has a category for spending, so it lowers that.
    Refund(String),
    /// It came back from savings that Straightline can't see.
    Savings,
    /// The plan doesn't spend from its account.
    Elsewhere,
}

pub struct Deposit {
    pub id: i64,
    pub day: Date,
    pub payee: String,
    pub account: String,
    pub category: Option<String>,
    pub amount: Money,
    /// Nothing if it's income.
    pub why: Option<Why>,
    /// Whether income from this payee comes again after a regular time.
    pub is_regular: bool,
    /// Whether it's in an account that the plan spends from.
    pub can_count: bool,
}

impl Deposit {
    /// Why it isn't counted, for people.
    pub fn reason(&self) -> String {
        match &self.why {
            None => String::new(),
            Some(Why::Transfer) => "Marked as a transfer".into(),
            Some(Why::Refund(category)) => format!("Lowers what you spent on {category}"),
            Some(Why::Savings) => "Came back from savings".into(),
            Some(Why::Elsewhere) => "The plan doesn’t use this account".into(),
        }
    }
}

pub struct Period {
    pub start: Date,
    pub end: Date,
    pub total: Money,
    /// The newest first.
    pub income: Vec<Deposit>,
    pub others: Vec<Deposit>,
}

/// The pay periods of a plan, the newest first. They are months if no regular pay was found.
pub async fn periods(db: &SqlitePool, plan: &Plan) -> Result<Vec<Period>> {
    let mut query = QueryBuilder::<Sqlite>::new(
        "SELECT * FROM (SELECT t.id, t.day, t.description, a.id AS account_id, a.name,
             c.name AS category, t.amount, ",
    );
    // A transfer between two accounts that Straightline knows is no question for anyone.
    query.push(FLOW).push(
        " AS flow FROM transactions t JOIN accounts a ON a.id = t.account_id
         LEFT JOIN categories c ON c.id = t.category_id
         WHERE a.tracked = 1 AND t.gone_at IS NULL AND t.transfer_with IS NULL
             AND a.kind NOT IN ('credit_card', 'loan', 'mortgage', 'property')
             AND t.currency = ",
    );
    query
        .push_bind(plan.currency.code().to_owned())
        .push(") WHERE flow IS 'in' OR amount > 0 ORDER BY day DESC, id DESC");
    type Row = (
        i64,
        String,
        String,
        i64,
        String,
        Option<String>,
        i64,
        Option<String>,
    );
    let rows: Vec<Row> = query.build_query_as().fetch_all(db).await?;
    let nothing = Money::new(0, plan.currency);
    let make = |(start, end)| Period {
        start,
        end,
        total: nothing,
        income: Vec::new(),
        others: Vec::new(),
    };
    let mut periods: Vec<Period> = plan.periods().into_iter().map(make).collect();
    for (id, day, payee, account_id, account, category, minor, flow) in rows {
        let day: Date = day.parse()?;
        let why = match (flow.as_deref(), &category) {
            (None, _) => Some(Why::Transfer),
            (Some("out"), category) => Some(Why::Refund(category.clone().unwrap_or_default())),
            (_, None) if sounds_like_saving(&payee) => Some(Why::Savings),
            _ if !plan.counts_in(account_id) => Some(Why::Elsewhere),
            _ => None,
        };
        let mut all = periods.iter_mut();
        let Some(period) = all.find(|p| (p.start..=p.end).contains(&day)) else {
            continue;
        };
        let deposit = Deposit {
            id,
            day,
            is_regular: plan.is_regular_income(&payee),
            can_count: plan.counts_in(account_id),
            payee,
            account,
            category,
            amount: Money::new(minor, plan.currency),
            why,
        };
        if deposit.why.is_some() {
            period.others.push(deposit);
        } else {
            period.total.minor = period.total.minor.saturating_add(minor);
            period.income.push(deposit);
        }
    }
    Ok(periods)
}

/// Says that money that came in is income, or that it isn't. Returns false if it isn't there.
pub async fn choose(db: &SqlitePool, id: i64, is_income: bool) -> sqlx::Result<bool> {
    if !is_income {
        return transactions::decide(db, id, Decision::Transfer).await;
    }
    let category: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM categories WHERE kind = 'income' ORDER BY look = 'income' DESC, id LIMIT 1",
    )
    .fetch_optional(db)
    .await?;
    // Without a category for income, money that comes in without one is income.
    let decision = category.map_or(Decision::NoCategory, Decision::Category);
    transactions::decide(db, id, decision).await
}
