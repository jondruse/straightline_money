//! Accounts and their balances.

use anyhow::{Context, Result, ensure};
use jiff::civil::Date;
use sqlx::{QueryBuilder, Sqlite, SqliteConnection, SqlitePool};

use crate::{
    money::{Currency, Money},
    now, recurring, simplefin, transfers, worth,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Checking,
    Savings,
    CreditCard,
    Loan,
    /// A HELOC, or another loan that people can borrow from again.
    CreditLine,
    Mortgage,
    Property,
    Other,
}

impl Kind {
    pub const ALL: [Self; 8] = [
        Self::Checking,
        Self::Savings,
        Self::CreditCard,
        Self::Loan,
        Self::CreditLine,
        Self::Mortgage,
        Self::Property,
        Self::Other,
    ];

    /// Whether people think of what they owe, and not of what is there.
    pub fn is_debt(self) -> bool {
        self == Self::CreditCard || self.is_loan()
    }

    pub fn is_loan(self) -> bool {
        matches!(self, Self::Loan | Self::CreditLine | Self::Mortgage)
    }

    /// Whether it can be for a house, so that the value of the house goes with it.
    pub fn has_property(self) -> bool {
        matches!(self, Self::CreditLine | Self::Mortgage)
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
            Self::CreditLine => "HELOC or credit line",
            Self::Mortgage => "Mortgage",
            Self::Property => "Property",
            Self::Other => "Something else",
        }
    }

    /// How the database has it: a credit line is a kind of loan there.
    pub fn stored(self) -> (&'static str, bool) {
        match self {
            Self::CreditLine => (Self::Loan.name(), true),
            other => (other.name(), false),
        }
    }

    pub fn from_stored(name: &str, is_credit_line: bool) -> Option<Self> {
        match Self::from_name(name)? {
            Self::Loan if is_credit_line => Some(Self::CreditLine),
            other => Some(other),
        }
    }

    /// The name used in forms.
    pub fn name(self) -> &'static str {
        match self {
            Self::Checking => "checking",
            Self::Savings => "savings",
            Self::CreditCard => "credit_card",
            Self::Loan => "loan",
            Self::CreditLine => "credit_line",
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
        "INSERT INTO accounts
             (name, institution, kind, is_credit_line, currency, provider, provider_id, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?) RETURNING id",
    )
    .bind(new.name)
    .bind(new.institution)
    .bind(new.kind.stored().0)
    .bind(new.kind.stored().1)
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
    /// The property that this loan is for.
    pub property: Option<i64>,
}

impl Listed {
    pub fn is_same(&self, id: &Option<i64>) -> bool {
        *id == Some(self.id)
    }

    pub fn is_kind(&self, kind: &Kind) -> bool {
        self.kind == *kind
    }

    /// The name of its icon.
    pub fn look(&self) -> &'static str {
        look(self.kind, &self.name)
    }
}

/// The name of the icon for an account of this kind with this name.
pub fn look(kind: Kind, name: &str) -> &'static str {
    let name = name.to_lowercase();
    let mut words = name.split(|c: char| !c.is_alphanumeric());
    let is_car = words.any(|w| matches!(w, "car" | "auto" | "truck" | "vehicle" | "van"));
    match kind {
        Kind::Loan | Kind::Property if is_car => "car",
        Kind::Checking => "budget",
        Kind::Savings => "shield",
        Kind::CreditCard => "card",
        Kind::Loan => "bank",
        Kind::CreditLine => "key",
        Kind::Mortgage | Kind::Property => "home",
        Kind::Other => "other",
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
        bool,
        i64,
        bool,
        bool,
        Option<i64>,
    );
    let held = worth::load(db).await?;
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, name, institution, kind, currency, is_credit_line,
             (SELECT COUNT(*) FROM transactions
                 WHERE account_id = accounts.id AND gone_at IS NULL),
             tracked, connection_id IS NOT NULL, property_id
         FROM accounts ORDER BY id",
    )
    .fetch_all(db)
    .await?;
    rows.into_iter()
        .map(
            |(
                id,
                name,
                institution,
                kind,
                code,
                line,
                transactions,
                tracked,
                connected,
                property,
            )| {
                let currency = code.parse()?;
                let held = held.iter().find(|h| h.id == id);
                Ok(Listed {
                    id,
                    name,
                    institution,
                    kind: Kind::from_stored(&kind, line)
                        .context("an account has an unknown kind")?,
                    currency,
                    transactions,
                    balance: held
                        .and_then(worth::Account::latest)
                        .map(|m| Money::new(m, currency)),
                    tracked,
                    connected,
                    property,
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
    sqlx::query("UPDATE accounts SET kind = ?, is_credit_line = ?, tracked = ? WHERE id = ?")
        .bind(kind.stored().0)
        .bind(kind.stored().1)
        .bind(tracked)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    // Which moves count as transfers depends on both.
    let_go(&mut tx, id).await?;
    transfers::find(&mut tx).await?;
    recurring::refresh(&mut tx).await?;
    tx.commit().await
}

/// Ends the transfers to and from an account that Straightline found. What people decided stays.
async fn let_go(db: &mut SqliteConnection, id: i64) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE transactions SET is_transfer = 0, transfer_with = NULL, transfer_by = NULL
         WHERE transfer_by = 'match' AND (account_id = ?1 OR transfer_with IN
             (SELECT id FROM transactions WHERE account_id = ?1))",
    )
    .bind(id)
    .execute(db)
    .await?;
    Ok(())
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

/// What goes away with an account.
pub struct Contents {
    pub transactions: i64,
    pub balances: i64,
    /// Recurring payments that only this account pays.
    pub recurring: Vec<String>,
    /// Goals that count what is in it.
    pub goals: Vec<String>,
    /// Loans that count it as their property.
    pub loans: Vec<String>,
    /// Whether a sync would bring it back if nobody remembered.
    pub is_synced: bool,
}

/// The recurring payments with charges in this account, and in no other one.
const ONLY_HERE: &str = " FROM recurring WHERE by_hand = 0
    AND EXISTS (SELECT 1 FROM transactions t WHERE t.recurring_id = recurring.id)
    AND NOT EXISTS (SELECT 1 FROM transactions t WHERE t.recurring_id = recurring.id
        AND t.account_id <> ";

pub async fn contents(db: &SqlitePool, id: i64) -> sqlx::Result<Contents> {
    let (transactions, balances, is_synced) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM transactions WHERE account_id = ?1 AND gone_at IS NULL),
             (SELECT COUNT(*) FROM balances WHERE account_id = ?1),
             COALESCE((SELECT provider = ?2 FROM accounts WHERE id = ?1), 0)",
    )
    .bind(id)
    .bind(simplefin::SOURCE.name)
    .fetch_one(db)
    .await?;
    let mut recurring = QueryBuilder::<Sqlite>::new("SELECT name");
    recurring
        .push(ONLY_HERE)
        .push_bind(id)
        .push(") ORDER BY name");
    let names = async |query: &'static str| {
        let query = sqlx::query_scalar(query).bind(id);
        query.fetch_all(db).await
    };
    Ok(Contents {
        transactions,
        balances,
        is_synced,
        recurring: recurring.build_query_scalar().fetch_all(db).await?,
        goals: names("SELECT name FROM goals WHERE account_id = ? ORDER BY id").await?,
        loans: names("SELECT name FROM accounts WHERE property_id = ? ORDER BY id").await?,
    })
}

/// Deletes an account with everything in it. A synced one is remembered, so that the next sync
/// doesn't bring it back. Returns false if it isn't there.
pub async fn delete(db: &SqlitePool, id: i64) -> sqlx::Result<bool> {
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query(
        "INSERT INTO deleted_accounts (provider, provider_id, bank_id, name, deleted_at)
         SELECT provider, provider_id, bank_id, name, ? FROM accounts
         WHERE id = ? AND provider = ?
         ON CONFLICT DO NOTHING",
    )
    .bind(now())
    .bind(id)
    .bind(simplefin::SOURCE.name)
    .execute(&mut *tx)
    .await?;
    let_go(&mut tx, id).await?;
    for forget in [
        "UPDATE recurring SET loan_id = NULL, loan_by = NULL WHERE loan_id = ?",
        "UPDATE transactions SET loan_id = NULL, loan_by = NULL WHERE loan_id = ?",
    ] {
        sqlx::query(forget).bind(id).execute(&mut *tx).await?;
    }
    let mut recurring = QueryBuilder::<Sqlite>::new("DELETE");
    recurring.push(ONLY_HERE).push_bind(id).push(")");
    recurring.build().execute(&mut *tx).await?;
    let done = sqlx::query("DELETE FROM accounts WHERE id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    transfers::find(&mut tx).await?;
    recurring::refresh(&mut tx).await?;
    tx.commit().await?;
    Ok(done.rows_affected() > 0)
}

/// The synced accounts that people deleted: the ID at the provider, and the name.
pub async fn deleted(db: &SqlitePool) -> sqlx::Result<Vec<(String, String)>> {
    sqlx::query_as(
        "SELECT provider_id, name FROM deleted_accounts WHERE provider = ? ORDER BY deleted_at",
    )
    .bind(simplefin::SOURCE.name)
    .fetch_all(db)
    .await
}

/// Lets the next sync add an account again.
pub async fn allow_again(db: &SqlitePool, provider_id: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM deleted_accounts WHERE provider = ? AND provider_id = ?")
        .bind(simplefin::SOURCE.name)
        .bind(provider_id)
        .execute(db)
        .await?;
    Ok(())
}
