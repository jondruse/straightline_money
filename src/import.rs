//! The one way that a provider's transactions get into the database.
//!
//! Sending the same transactions again changes nothing, so every provider can safely
//! overlap with what it sent before.

use std::collections::HashSet;

use anyhow::{Context, Result, ensure};
use jiff::civil::Date;
use sqlx::{SqliteConnection, SqlitePool};

use crate::{accounts, categories, money::Money, now, recurring, transfers};

/// How long a bank may take to post a pending transaction.
const DAYS_TO_POST: i64 = 10;

/// Where transactions come from. A provider's job is to turn what it gets into a `Statement`,
/// and everything after that is the same for all of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Source {
    pub name: &'static str,
    /// Whether it may change entries that are here already. Files only ever add.
    pub updates: bool,
}

/// What a source knows about one account.
#[derive(Clone, Debug)]
pub struct Statement {
    pub source: Source,
    pub transactions: Vec<Incoming>,
    /// What the account held at the end of a day.
    pub balance: Option<(Date, Money)>,
    /// Set if these are all the transactions there are since that day, so that a pending one
    /// that is missing must be gone.
    pub complete_since: Option<Date>,
}

/// One transaction, as a provider sent it.
#[derive(Clone, Debug)]
pub struct Incoming {
    /// The provider's ID, which is unique within the account.
    pub provider_id: String,
    pub day: Date,
    pub amount: Money,
    pub description: String,
    pub pending: bool,
    /// What the source calls its category.
    pub category: Option<String>,
    /// The untouched original. It must hold no secrets, because it is stored as it is.
    pub raw: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub added: usize,
    pub updated: usize,
    pub unchanged: usize,
}

/// Adds or updates one account's transactions. Either all of them are saved, or none.
pub async fn import(db: &SqlitePool, account_id: i64, statement: &Statement) -> Result<Summary> {
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    let summary = import_in(&mut tx, account_id, statement).await?;
    tx.commit().await?;
    Ok(summary)
}

/// The same, as part of a larger database transaction.
pub async fn import_in(
    db: &mut SqliteConnection,
    account_id: i64,
    statement: &Statement,
) -> Result<Summary> {
    let currency = accounts::currency(db, account_id)
        .await
        .context("there is no such account")?;
    let Statement {
        source,
        transactions: batch,
        balance,
        complete_since,
    } = statement;
    for new in batch {
        ensure!(!new.provider_id.is_empty(), "a transaction has no ID");
        ensure!(
            new.amount.currency == currency,
            "this account holds {currency}, not {}",
            new.amount.currency
        );
    }
    let ids: HashSet<&str> = batch.iter().map(|n| n.provider_id.as_str()).collect();
    let mut summary = Summary::default();
    let known = categories::all(&mut *db).await?;
    for new in batch {
        let mut existing = find_by_id(db, account_id, &new.provider_id).await?;
        if existing.is_none() {
            existing = find_pending(db, account_id, new, &ids, *complete_since).await?;
        }
        if existing.is_none() {
            existing = find_elsewhere(db, account_id, new, source).await?;
        }
        let id = match existing {
            Some(id) => {
                if source.updates && update(db, id, new).await? {
                    summary.updated += 1;
                } else {
                    summary.unchanged += 1;
                }
                id
            }
            None => {
                summary.added += 1;
                insert(db, account_id, new).await?
            }
        };
        keep_record(db, account_id, id, new, source.name).await?;
        let words = new.category.as_deref().unwrap_or_default();
        if let Some(category) = categories::from_bank(&known, words) {
            sqlx::query("UPDATE transactions SET file_category_id = ? WHERE id = ?")
                .bind(category.id)
                .bind(id)
                .execute(&mut *db)
                .await?;
        }
    }
    if let Some(since) = complete_since {
        drop_missing(db, account_id, &ids, *since).await?;
    }
    categories::sort(db, Some(account_id)).await?;
    transfers::find(db).await?;
    recurring::refresh(db).await?;
    if let Some((day, amount)) = *balance
        && (source.updates || !accounts::is_connected(db, account_id).await?)
    {
        accounts::set_balance(db, account_id, day, amount).await?;
    }
    Ok(summary)
}

/// Finds the same transaction from a different source, such as a CSV file and then an OFX file.
/// Descriptions differ between sources, so the day and amount decide. Each entry matches one
/// record per source at most, so two equal purchases on one day stay two.
///
/// A synced transaction may differ by a day because of time zones, or by a few if the
/// description is the same, because some files have the day of purchase and not of posting.
async fn find_elsewhere(
    db: &mut SqliteConnection,
    account_id: i64,
    new: &Incoming,
    source: &Source,
) -> sqlx::Result<Option<i64>> {
    sqlx::query_scalar(
        "SELECT id FROM transactions
         WHERE account_id = ?1 AND amount = ?2 AND gone_at IS NULL
             AND (day = ?3 OR (?6 = 1 AND abs(julianday(day) - julianday(?3)) <=
                 CASE WHEN description = ?5 COLLATE NOCASE THEN 4 ELSE 1 END))
             AND NOT EXISTS (
                 SELECT 1 FROM imported_records
                 WHERE transaction_id = transactions.id AND source = ?4)
         ORDER BY abs(julianday(day) - julianday(?3)), description = ?5 COLLATE NOCASE DESC, id
         LIMIT 1",
    )
    .bind(account_id)
    .bind(new.amount.minor)
    .bind(new.day.to_string())
    .bind(source.name)
    .bind(&new.description)
    .bind(source.updates)
    .fetch_optional(db)
    .await
}

/// Finds a transaction by any ID the provider has ever used for it.
async fn find_by_id(
    db: &mut SqliteConnection,
    account_id: i64,
    provider_id: &str,
) -> sqlx::Result<Option<i64>> {
    sqlx::query_scalar(
        "SELECT transaction_id FROM imported_records WHERE account_id = ? AND provider_id = ? LIMIT 1",
    )
    .bind(account_id)
    .bind(provider_id)
    .fetch_optional(db)
    .await
}

/// Some banks give a transaction a new ID when it posts. This finds the pending one it was:
/// same amount and description, at most a few days earlier. The description may be different
/// too if the pending one has disappeared.
async fn find_pending(
    db: &mut SqliteConnection,
    account_id: i64,
    new: &Incoming,
    batch_ids: &HashSet<&str>,
    complete_since: Option<Date>,
) -> sqlx::Result<Option<i64>> {
    if new.pending {
        return Ok(None);
    }
    let candidates: Vec<(i64, String)> = sqlx::query_as(
        "SELECT id, provider_id FROM transactions
         WHERE account_id = ?1 AND pending = 1 AND amount = ?2 AND provider_id IS NOT NULL
           AND (description = ?5 COLLATE NOCASE OR gone_at IS NOT NULL OR day >= ?6)
           AND julianday(?3) - julianday(day) BETWEEN 0 AND ?4
         ORDER BY description = ?5 COLLATE NOCASE DESC, day, id",
    )
    .bind(account_id)
    .bind(new.amount.minor)
    .bind(new.day.to_string())
    .bind(DAYS_TO_POST)
    .bind(&new.description)
    .bind(complete_since.map(|d| d.to_string()))
    .fetch_all(db)
    .await?;
    // If the provider still sends the pending one under its own ID, it is a different purchase.
    Ok(candidates
        .into_iter()
        .find(|(_, id)| !batch_ids.contains(id.as_str()))
        .map(|(id, _)| id))
}

async fn insert(db: &mut SqliteConnection, account_id: i64, new: &Incoming) -> sqlx::Result<i64> {
    sqlx::query_scalar(
        "INSERT INTO transactions
             (account_id, provider_id, day, amount, currency, description, pending, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?) RETURNING id",
    )
    .bind(account_id)
    .bind(&new.provider_id)
    .bind(new.day.to_string())
    .bind(new.amount.minor)
    .bind(new.amount.currency.code())
    .bind(&new.description)
    .bind(new.pending)
    .bind(now())
    .fetch_one(db)
    .await
}

/// Takes over the provider's changes, and says whether there were any.
/// A posted transaction never goes back to pending, so late pending copies are ignored.
/// A pending one never moves to a later day, because some banks send no day until it posts.
async fn update(db: &mut SqliteConnection, id: i64, new: &Incoming) -> sqlx::Result<bool> {
    let changed = sqlx::query(
        "UPDATE transactions
         SET provider_id = ?1, day = CASE WHEN ?5 = 1 THEN MIN(day, ?2) ELSE ?2 END, amount = ?3,
             description = ?4, pending = ?5, gone_at = NULL
         WHERE id = ?6 AND (pending = 1 OR ?5 = 0)
           AND ((provider_id, amount, description, pending) IS NOT (?1, ?3, ?4, ?5)
               OR day <> CASE WHEN ?5 = 1 THEN MIN(day, ?2) ELSE ?2 END OR gone_at IS NOT NULL)",
    )
    .bind(&new.provider_id)
    .bind(new.day.to_string())
    .bind(new.amount.minor)
    .bind(&new.description)
    .bind(new.pending)
    .bind(id)
    .execute(db)
    .await?;
    Ok(changed.rows_affected() > 0)
}

/// Hides pending transactions that the bank no longer has. Holds at hotels and gas stations
/// often end like this.
async fn drop_missing(
    db: &mut SqliteConnection,
    account_id: i64,
    batch_ids: &HashSet<&str>,
    since: Date,
) -> sqlx::Result<()> {
    let pending: Vec<(i64, String)> = sqlx::query_as(
        "SELECT id, provider_id FROM transactions
         WHERE account_id = ? AND pending = 1 AND gone_at IS NULL AND day >= ?
             AND provider_id IS NOT NULL",
    )
    .bind(account_id)
    .bind(since.to_string())
    .fetch_all(&mut *db)
    .await?;
    for (id, _) in pending
        .iter()
        .filter(|(_, p)| !batch_ids.contains(p.as_str()))
    {
        sqlx::query("UPDATE transactions SET gone_at = ? WHERE id = ?")
            .bind(now())
            .bind(id)
            .execute(&mut *db)
            .await?;
    }
    Ok(())
}

async fn keep_record(
    db: &mut SqliteConnection,
    account_id: i64,
    transaction_id: i64,
    new: &Incoming,
    source: &str,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO imported_records (account_id, provider_id, transaction_id, raw, received_at, source)
         VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT DO NOTHING",
    )
    .bind(account_id)
    .bind(&new.provider_id)
    .bind(transaction_id)
    .bind(&new.raw)
    .bind(now())
    .bind(source)
    .execute(db)
    .await?;
    Ok(())
}
