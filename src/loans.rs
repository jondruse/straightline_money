//! Which payments go to a loan. The plan counts those with the loan, and not with the bills.
//!
//! `find` runs after every import. It never changes what a person decided.

use std::collections::HashMap;

use jiff::civil::Date;
use sqlx::{SqliteConnection, SqlitePool};

use crate::{cycles::days_between, recurring};

/// How far apart a payment and its entry in the loan may be.
const DAYS_APART: i64 = 5;

struct Loan {
    id: i64,
    name: String,
    currency: String,
    /// The size of each entry. Banks don't agree on the sign.
    entries: Vec<(Date, i64)>,
}

impl Loan {
    fn has(&self, day: Date, cents: i64) -> bool {
        let mut all = self.entries.iter();
        all.any(|(d, size)| *size == cents && days_between(*d, day).abs() <= DAYS_APART)
    }

    /// "HOME LOAN PAYMENT" goes to "Home Loan". A loan that is named "Home" says nothing about
    /// "HOME DEPOT", so there has to be another word too.
    fn is_named(&self, payee: &str) -> bool {
        self.name.chars().count() >= 4 && payee.contains(&self.name) && sounds_like_payment(payee)
    }
}

fn sounds_like_payment(payee: &str) -> bool {
    const WORDS: [&str; 11] = [
        "payment", "pymt", "pmt", "autopay", "auto pay", "epay", "loan", "mortgage", "heloc",
        "transfer", "xfer",
    ];
    WORDS.iter().any(|w| payee.contains(w))
}

#[derive(sqlx::FromRow)]
struct Payment {
    id: i64,
    day: String,
    cents: i64,
    currency: String,
    payee: String,
    recurring_id: Option<i64>,
    loan_id: Option<i64>,
    by_person: bool,
}

fn unreadable(error: jiff::Error) -> sqlx::Error {
    sqlx::Error::Decode(error.into())
}

/// Finds the loan that each payment goes to, unless a person decided it.
pub async fn find(db: &mut SqliteConnection) -> sqlx::Result<()> {
    let rows: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT id, lower(name), currency FROM accounts
         WHERE tracked = 1 AND kind IN ('loan', 'mortgage') ORDER BY id",
    )
    .fetch_all(&mut *db)
    .await?;
    let mut loans = Vec::with_capacity(rows.len());
    for (id, name, currency) in rows {
        let entries: Vec<(String, i64)> = sqlx::query_as(
            "SELECT day, abs(amount) FROM transactions WHERE account_id = ? AND gone_at IS NULL",
        )
        .bind(id)
        .fetch_all(&mut *db)
        .await?;
        let entries = entries
            .into_iter()
            .map(|(day, size)| Ok((day.parse().map_err(unreadable)?, size)))
            .collect::<sqlx::Result<_>>()?;
        loans.push(Loan {
            id,
            name,
            currency,
            entries,
        });
    }
    let payments: Vec<Payment> = if loans.is_empty() {
        Vec::new()
    } else {
        sqlx::query_as(
            "SELECT t.id, t.day, -t.amount AS cents, t.currency, lower(t.description) AS payee,
                 t.recurring_id, t.loan_id, t.loan_by IS 'person' AS by_person
             FROM transactions t JOIN accounts a ON a.id = t.account_id
             WHERE t.amount < 0 AND t.gone_at IS NULL AND t.is_transfer = 0 AND a.tracked = 1
                 AND a.kind NOT IN ('loan', 'mortgage', 'property')",
        )
        .fetch_all(&mut *db)
        .await?
    };

    // For each recurring payment and loan: how many payments are in the loan too, and how many
    // have its name.
    let mut signs: HashMap<(i64, i64), (usize, usize)> = HashMap::new();
    let mut single: HashMap<i64, i64> = HashMap::new();
    for payment in &payments {
        let day: Date = payment.day.parse().map_err(unreadable)?;
        for loan in loans.iter().filter(|l| l.currency == payment.currency) {
            let has = loan.has(day, payment.cents);
            let is_named = loan.is_named(&payment.payee);
            if let Some(item) = payment.recurring_id {
                let (same, named) = signs.entry((item, loan.id)).or_default();
                *same += usize::from(has);
                *named += usize::from(is_named);
            } else if has && sounds_like_payment(&payment.payee) {
                single.entry(payment.id).or_insert(loan.id);
            }
        }
    }
    let known: Vec<(i64, Option<i64>)> =
        sqlx::query_as("SELECT id, loan_id FROM recurring WHERE loan_by IS NOT 'person'")
            .fetch_all(&mut *db)
            .await?;
    for (item, before) in known {
        let mine = loans.iter().filter_map(|loan| {
            let (same, named) = signs.get(&(item, loan.id)).copied().unwrap_or_default();
            // Once can be a coincidence.
            (same >= 2 || named > 0).then_some(((same, named), loan.id))
        });
        let mut mine: Vec<((usize, usize), i64)> = mine.collect();
        mine.sort_by(|a, b| b.cmp(a));
        let found = match mine[..] {
            // Two loans with the same name are for a person to tell apart.
            [first, second, ..] if first.0 == second.0 => None,
            [first, ..] => Some(first.1),
            [] => None,
        };
        if found != before {
            sqlx::query("UPDATE recurring SET loan_id = ?, loan_by = ? WHERE id = ?")
                .bind(found)
                .bind(found.map(|_| "match"))
                .bind(item)
                .execute(&mut *db)
                .await?;
        }
    }
    let mine = payments.iter().filter(|p| !p.by_person);
    for payment in mine {
        let found = single.get(&payment.id).copied();
        if found != payment.loan_id {
            sqlx::query("UPDATE transactions SET loan_id = ?, loan_by = ? WHERE id = ?")
                .bind(found)
                .bind(found.map(|_| "match"))
                .bind(payment.id)
                .execute(&mut *db)
                .await?;
        }
    }
    Ok(())
}

/// A person says which recurring payment goes to a loan. Nothing means none of them.
/// Returns false if one of the two isn't there.
pub async fn choose_payment(db: &SqlitePool, loan: i64, item: Option<i64>) -> sqlx::Result<bool> {
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    if let Some(item) = item {
        let chosen = sqlx::query(
            "UPDATE recurring SET loan_id = a.id, loan_by = 'person', decided = 1
             FROM accounts a
             WHERE recurring.id = ? AND a.id = ? AND a.kind IN ('loan', 'mortgage')
                 AND a.currency = recurring.currency",
        )
        .bind(item)
        .bind(loan)
        .execute(&mut *tx)
        .await?;
        if chosen.rows_affected() == 0 {
            return Ok(false);
        }
    }
    sqlx::query(
        "UPDATE recurring SET loan_id = NULL, loan_by = 'person'
         WHERE loan_id = ? AND id IS NOT ?",
    )
    .bind(loan)
    .bind(item)
    .execute(&mut *tx)
    .await?;
    recurring::refresh(&mut tx).await?;
    tx.commit().await?;
    Ok(true)
}

/// A person says which loan one payment goes to, or that it goes to none.
pub async fn choose_loan(
    db: &SqlitePool,
    transaction: i64,
    loan: Option<i64>,
) -> sqlx::Result<bool> {
    let done = sqlx::query(
        "UPDATE transactions SET loan_id = ?1, loan_by = 'person'
         WHERE id = ?2 AND amount < 0 AND (?1 IS NULL OR EXISTS (
             SELECT 1 FROM accounts a WHERE a.id = ?1 AND a.kind IN ('loan', 'mortgage')
                 AND a.currency = transactions.currency))",
    )
    .bind(loan)
    .bind(transaction)
    .execute(db)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// Says which property a loan is for.
pub async fn choose_property(
    db: &mut SqliteConnection,
    loan: i64,
    property: Option<i64>,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE accounts SET property_id =
             (SELECT p.id FROM accounts p WHERE p.id = ? AND p.kind = 'property')
         WHERE id = ?",
    )
    .bind(property)
    .bind(loan)
    .execute(db)
    .await?;
    Ok(())
}
