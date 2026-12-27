//! Accounts and their balances.

use anyhow::{Context, Result, ensure};
use jiff::civil::Date;
use sqlx::{SqliteConnection, SqlitePool};

use crate::{
    money::{Currency, Money},
    now, recurring, transfers,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Checking,
    Savings,
    CreditCard,
    Loan,
    Mortgage,
    Property,
    Other,
}

impl Kind {
    pub const ALL: [Self; 7] = [
        Self::Checking,
        Self::Savings,
        Self::CreditCard,
        Self::Loan,
        Self::Mortgage,
        Self::Property,
        Self::Other,
    ];

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.name() == name)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Checking => "Checking",
            Self::Savings => "Savings",
            Self::CreditCard => "Credit card",
            Self::Loan => "Loan",
            Self::Mortgage => "Mortgage",
            Self::Property => "Property",
            Self::Other => "Something else",
        }
    }

    /// The name used in the database.
    pub fn name(self) -> &'static str {
        match self {
            Self::Checking => "checking",
            Self::Savings => "savings",
            Self::CreditCard => "credit_card",
            Self::Loan => "loan",
            Self::Mortgage => "mortgage",
            Self::Property => "property",
            Self::Other => "other",
        }
    }
}

pub struct NewAccount<'a> {
    pub name: &'a str,
    pub institution: Option<&'a str>,
    pub kind: Kind,
    pub currency: Currency,
    /// The provider's name and its ID for this account, unless it was added by hand.
    pub provider: Option<(&'a str, &'a str)>,
}

pub async fn add(db: &mut SqliteConnection, new: &NewAccount<'_>) -> sqlx::Result<i64> {
    sqlx::query_scalar(
        "INSERT INTO accounts (name, institution, kind, currency, provider, provider_id, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?) RETURNING id",
    )
    .bind(new.name)
    .bind(new.institution)
    .bind(new.kind.name())
    .bind(new.currency.code())
    .bind(new.provider.map(|p| p.0))
    .bind(new.provider.map(|p| p.1))
    .bind(now())
    .fetch_one(db)
    .await
}

pub async fn currency(db: &mut SqliteConnection, account_id: i64) -> Result<Currency> {
    let code: String = sqlx::query_scalar("SELECT currency FROM accounts WHERE id = ?")
        .bind(account_id)
        .fetch_one(db)
        .await?;
    code.parse()
}

/// The currency of most transactions, which budgets and totals are in.
pub async fn main_currency(db: &SqlitePool) -> Result<Currency> {
    let code: Option<String> = sqlx::query_scalar(
        "SELECT currency FROM accounts WHERE tracked = 1 GROUP BY currency
         ORDER BY SUM((SELECT COUNT(*) FROM transactions WHERE account_id = accounts.id)) DESC,
             MIN(id) LIMIT 1",
    )
    .fetch_optional(db)
    .await?;
    code.map_or(Ok(Currency::USD), |c| c.parse())
}

/// Whether a provider keeps this account up to date.
pub async fn is_connected(db: &mut SqliteConnection, account_id: i64) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT connection_id IS NOT NULL FROM accounts WHERE id = ?")
        .bind(account_id)
        .fetch_one(db)
        .await
}

/// An account with what a list of accounts shows.
pub struct Listed {
    pub id: i64,
    pub name: String,
    pub institution: Option<String>,
    pub kind: Kind,
    pub currency: Currency,
    pub transactions: i64,
    pub balance: Option<Money>,
    pub tracked: bool,
    /// Whether a provider keeps it up to date.
    pub connected: bool,
}

impl Listed {
    pub fn is_kind(&self, kind: &Kind) -> bool {
        self.kind == *kind
    }
}

/// What an account holds. Banks don't agree on the sign of a loan, so a loan is always a debt.
const BALANCE: &str = "CASE WHEN accounts.kind IN ('loan', 'mortgage')
    THEN -abs(balances.amount) ELSE balances.amount END";

/// The accounts that count, oldest first.
pub async fn list(db: &SqlitePool) -> Result<Vec<Listed>> {
    let mut all = list_all(db).await?;
    all.retain(|a| a.tracked);
    Ok(all)
}

/// The same, with the ones that are switched off.
pub async fn list_all(db: &SqlitePool) -> Result<Vec<Listed>> {
    type Row = (
        i64,
        String,
        Option<String>,
        String,
        String,
        i64,
        Option<i64>,
        bool,
        bool,
    );
    let mut query = sqlx::QueryBuilder::<sqlx::Sqlite>::new(
        "SELECT id, name, institution, kind, currency,
             (SELECT COUNT(*) FROM transactions
                 WHERE account_id = accounts.id AND gone_at IS NULL),
             (SELECT ",
    );
    query.push(BALANCE).push(
        " FROM balances WHERE account_id = accounts.id ORDER BY day DESC LIMIT 1),
             tracked, connection_id IS NOT NULL
         FROM accounts ORDER BY id",
    );
    let rows: Vec<Row> = query.build_query_as().fetch_all(db).await?;
    rows.into_iter()
        .map(
            |(id, name, institution, kind, code, transactions, minor, tracked, connected)| {
                let currency = code.parse()?;
                Ok(Listed {
                    id,
                    name,
                    institution,
                    kind: Kind::from_name(&kind).context("an account has an unknown kind")?,
                    currency,
                    transactions,
                    balance: minor.map(|m| Money::new(m, currency)),
                    tracked,
                    connected,
                })
            },
        )
        .collect()
}

/// Accounts that no provider ever sent, which a synced one could be the same as.
pub async fn from_files(db: &SqlitePool) -> sqlx::Result<Vec<(i64, String)>> {
    sqlx::query_as(
        "SELECT id, name FROM accounts WHERE provider IS NULL AND EXISTS (
             SELECT 1 FROM transactions WHERE account_id = accounts.id) ORDER BY id",
    )
    .fetch_all(db)
    .await
}

/// Changes an account's type, and whether it counts.
pub async fn change(db: &SqlitePool, id: i64, kind: Kind, tracked: bool) -> sqlx::Result<()> {
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query("UPDATE accounts SET kind = ?, tracked = ? WHERE id = ?")
        .bind(kind.name())
        .bind(tracked)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    // Which moves count as transfers depends on both. What people decided stays.
    sqlx::query(
        "UPDATE transactions SET is_transfer = 0, transfer_with = NULL, transfer_by = NULL
         WHERE transfer_by = 'match' AND (account_id = ?1 OR transfer_with IN
             (SELECT id FROM transactions WHERE account_id = ?1))",
    )
    .bind(id)
    .execute(&mut *tx)
    .await?;
    transfers::find(&mut tx).await?;
    recurring::refresh(&mut tx).await?;
    tx.commit().await
}

/// Records what an account held at the end of a day, replacing an earlier figure for that day.
pub async fn set_balance(
    db: &mut SqliteConnection,
    account_id: i64,
    day: Date,
    balance: Money,
) -> Result<()> {
    let expected = currency(db, account_id).await?;
    ensure!(
        balance.currency == expected,
        "this account holds {expected}, not {}",
        balance.currency
    );
    sqlx::query(
        "INSERT INTO balances (account_id, day, amount, currency) VALUES (?, ?, ?, ?)
         ON CONFLICT (account_id, day) DO UPDATE SET amount = excluded.amount",
    )
    .bind(account_id)
    .bind(day.to_string())
    .bind(balance.minor)
    .bind(balance.currency.code())
    .execute(db)
    .await?;
    Ok(())
}

/// What the household owned minus what it owed at the end of a day, for each currency.
/// Each account counts with its latest balance up to then.
pub async fn net_worth(db: &SqlitePool, day: Date) -> Result<Vec<Money>> {
    let mut query = sqlx::QueryBuilder::<sqlx::Sqlite>::new("SELECT SUM(");
    query.push(BALANCE).push(
        "), balances.currency
         FROM accounts JOIN balances ON balances.account_id = accounts.id
         WHERE accounts.tracked = 1 AND balances.day = (
             SELECT MAX(day) FROM balances WHERE account_id = accounts.id AND day <= ",
    );
    query.push_bind(day.to_string());
    query.push(") GROUP BY balances.currency ORDER BY balances.currency");
    let rows: Vec<(i64, String)> = query.build_query_as().fetch_all(db).await?;
    rows.into_iter()
        .map(|(minor, code)| Ok(Money::new(minor, code.parse()?)))
        .collect()
}
