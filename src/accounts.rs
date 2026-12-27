//! Accounts and their balances.

use anyhow::{Context, Result, ensure};
use jiff::civil::Date;
use sqlx::{SqliteConnection, SqlitePool};

use crate::{
    money::{Currency, Money},
    now, recurring, transfers, worth,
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

    /// Whether people think of what they owe, and not of what is there.
    pub fn is_debt(self) -> bool {
        matches!(self, Self::CreditCard | Self::Loan | Self::Mortgage)
    }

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
    /// Whether no provider ever sent it.
    pub by_hand: bool,
}

impl Listed {
    /// Whether it was added by hand and nothing depends on it.
    pub fn can_delete(&self) -> bool {
        self.by_hand && self.transactions == 0
    }

    pub fn is_kind(&self, kind: &Kind) -> bool {
        self.kind == *kind
    }
}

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
        bool,
        bool,
        bool,
    );
    let held = worth::load(db).await?;
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, name, institution, kind, currency,
             (SELECT COUNT(*) FROM transactions
                 WHERE account_id = accounts.id AND gone_at IS NULL),
             tracked, connection_id IS NOT NULL, provider IS NULL
         FROM accounts ORDER BY id",
    )
    .fetch_all(db)
    .await?;
    rows.into_iter()
        .map(
            |(id, name, institution, kind, code, transactions, tracked, connected, by_hand)| {
                let currency = code.parse()?;
                let held = held.iter().find(|h| h.id == id);
                Ok(Listed {
                    id,
                    name,
                    institution,
                    kind: Kind::from_name(&kind).context("an account has an unknown kind")?,
                    currency,
                    transactions,
                    balance: held
                        .and_then(worth::Account::latest)
                        .map(|m| Money::new(m, currency)),
                    tracked,
                    connected,
                    by_hand,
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

/// Records a balance that a person entered, unless a provider keeps the account up to date.
pub async fn enter_balance(db: &SqlitePool, id: i64, day: Date, balance: Money) -> Result<bool> {
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    if is_connected(&mut tx, id).await? {
        return Ok(false);
    }
    set_balance(&mut tx, id, day, balance).await?;
    tx.commit().await?;
    Ok(true)
}

/// Takes back a balance, unless a provider keeps the account up to date.
pub async fn remove_balance(db: &SqlitePool, id: i64, day: Date) -> sqlx::Result<()> {
    sqlx::query(
        "DELETE FROM balances WHERE account_id = ? AND day = ?
             AND account_id IN (SELECT id FROM accounts WHERE connection_id IS NULL)",
    )
    .bind(id)
    .bind(day.to_string())
    .execute(db)
    .await?;
    Ok(())
}

pub async fn rename(db: &SqlitePool, id: i64, name: &str) -> sqlx::Result<()> {
    sqlx::query("UPDATE accounts SET name = ? WHERE id = ?")
        .bind(name)
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

/// Deletes an account that was added by hand. One with transactions stays.
pub async fn delete(db: &SqlitePool, id: i64) -> sqlx::Result<bool> {
    let done = sqlx::query(
        "DELETE FROM accounts WHERE id = ? AND provider IS NULL AND connection_id IS NULL
             AND NOT EXISTS (SELECT 1 FROM transactions WHERE account_id = accounts.id)",
    )
    .bind(id)
    .execute(db)
    .await?;
    Ok(done.rows_affected() > 0)
}
