//! Accounts and their balances.

use anyhow::{Result, ensure};
use jiff::civil::Date;
use sqlx::{SqliteConnection, SqlitePool};

use crate::{
    money::{Currency, Money},
    now,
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
    let rows: Vec<(i64, String)> = sqlx::query_as(
        "SELECT SUM(balances.amount), balances.currency
         FROM accounts JOIN balances ON balances.account_id = accounts.id
         WHERE accounts.tracked = 1 AND balances.day = (
             SELECT MAX(day) FROM balances WHERE account_id = accounts.id AND day <= ?)
         GROUP BY balances.currency ORDER BY balances.currency",
    )
    .bind(day.to_string())
    .fetch_all(db)
    .await?;
    rows.into_iter()
        .map(|(minor, code)| Ok(Money::new(minor, code.parse()?)))
        .collect()
}
