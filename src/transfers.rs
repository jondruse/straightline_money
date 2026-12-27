//! Moves between the household's own accounts, including card payments. Money that only
//! changes pockets is neither spending nor income.
//!
//! Loans are different: paying one isn't a transfer (see `loans`). But money from a credit line,
//! such as a HELOC, is no income, so moving it to another account is a transfer.

use sqlx::{Sqlite, SqliteConnection};

/// How far apart the two halves may be. Card payments over a long weekend take this long.
const DAYS_APART: i64 = 5;

/// An equal amount isn't enough, because a $20 lunch and a $20 gift can fall on one day.
/// One half has to sound like a transfer too.
fn sounds_like_a_transfer(description: &str, other_account: &str) -> bool {
    const WORDS: [&str; 11] = [
        "transfer",
        "xfer",
        "payment",
        "pymt",
        "pmt",
        "autopay",
        "auto pay",
        "epay",
        "thank you",
        "advance",
        "heloc",
    ];
    let text = description.to_lowercase();
    let account = other_account.to_lowercase();
    WORDS.iter().any(|w| text.contains(w)) || (account.len() >= 4 && text.contains(&account))
}

#[derive(sqlx::FromRow)]
struct Pair {
    out_id: i64,
    in_id: i64,
    out_text: String,
    in_text: String,
    out_account: String,
    in_account: String,
}

/// Two undecided transactions, `o` out and `i` in, that cancel each other out. Closest first.
fn pairs() -> sqlx::QueryBuilder<Sqlite> {
    let mut query = sqlx::QueryBuilder::new(
        "SELECT o.id AS out_id, i.id AS in_id, o.description AS out_text,
             i.description AS in_text, oa.name AS out_account, ia.name AS in_account
         FROM transactions o
         JOIN transactions i ON i.amount = -o.amount AND i.currency = o.currency
             AND i.account_id <> o.account_id
         JOIN accounts oa ON oa.id = o.account_id
         JOIN accounts ia ON ia.id = i.account_id
         WHERE o.amount < 0 AND o.gone_at IS NULL AND i.gone_at IS NULL
             AND oa.tracked = 1 AND ia.tracked = 1
             AND (oa.kind NOT IN ('loan', 'mortgage', 'property') OR oa.is_credit_line = 1)
             AND ia.kind NOT IN ('loan', 'mortgage', 'property')
             AND abs(julianday(i.day) - julianday(o.day)) <= ",
    );
    query.push_bind(DAYS_APART);
    query
}

const CLOSEST: &str = " ORDER BY abs(julianday(i.day) - julianday(o.day)), o.id, i.id";

/// Finds transfers among everything that nobody has decided about.
pub async fn find(db: &mut SqliteConnection) -> sqlx::Result<()> {
    // A match ends when the amounts stop cancelling out, such as when a pending one changes.
    sqlx::query(
        "UPDATE transactions SET is_transfer = 0, transfer_with = NULL, transfer_by = NULL
         WHERE transfer_by = 'match' AND NOT EXISTS (
             SELECT 1 FROM transactions other WHERE other.id = transactions.transfer_with
                 AND other.gone_at IS NULL AND transactions.gone_at IS NULL
                 AND other.transfer_with = transactions.id AND other.is_transfer = 1
                 AND other.amount = -transactions.amount)",
    )
    .execute(&mut *db)
    .await?;
    sqlx::query(
        "UPDATE transactions SET transfer_with = NULL
         WHERE transfer_by = 'person' AND transfer_with IS NOT NULL AND NOT EXISTS (
             SELECT 1 FROM transactions other WHERE other.id = transactions.transfer_with
                 AND other.gone_at IS NULL
                 AND other.transfer_with = transactions.id)",
    )
    .execute(&mut *db)
    .await?;
    let mut query = pairs();
    query.push(" AND o.transfer_by IS NULL AND i.transfer_by IS NULL");
    query.push(CLOSEST);
    let found: Vec<Pair> = query.build_query_as().fetch_all(&mut *db).await?;
    let mut taken = std::collections::HashSet::new();
    for pair in found {
        let sounds_right = sounds_like_a_transfer(&pair.out_text, &pair.in_account)
            || sounds_like_a_transfer(&pair.in_text, &pair.out_account);
        if !sounds_right || taken.contains(&pair.out_id) || taken.contains(&pair.in_id) {
            continue;
        }
        taken.extend([pair.out_id, pair.in_id]);
        join(db, pair.out_id, pair.in_id, "match").await?;
        join(db, pair.in_id, pair.out_id, "match").await?;
    }
    Ok(())
}

async fn join(db: &mut SqliteConnection, id: i64, other: i64, by: &str) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE transactions SET is_transfer = 1, transfer_with = ?, transfer_by = ? WHERE id = ?",
    )
    .bind(other)
    .bind(by)
    .bind(id)
    .execute(db)
    .await?;
    Ok(())
}

/// Lets go of the other half, which then counts again unless a person called it a transfer.
async fn release(db: &mut SqliteConnection, id: i64) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE transactions SET transfer_with = NULL,
             is_transfer = transfer_by IS 'person' AND is_transfer,
             transfer_by = CASE WHEN transfer_by = 'person' THEN 'person' END
         WHERE transfer_with = ?",
    )
    .bind(id)
    .execute(db)
    .await?;
    Ok(())
}

/// A person says that this is a transfer. The other half may be in an account that isn't here.
pub async fn mark(db: &mut SqliteConnection, id: i64) -> sqlx::Result<()> {
    release(db, id).await?;
    sqlx::query(
        "UPDATE transactions SET is_transfer = 1, transfer_with = NULL, transfer_by = 'person'
         WHERE id = ?",
    )
    .bind(id)
    .execute(&mut *db)
    .await?;
    let mut query = pairs();
    query.push(" AND ((o.id = ").push_bind(id);
    query
        .push(" AND i.transfer_by IS NULL) OR (i.id = ")
        .push_bind(id);
    query.push(" AND o.transfer_by IS NULL))");
    query.push(CLOSEST).push(" LIMIT 1");
    let found: Option<Pair> = query.build_query_as().fetch_optional(&mut *db).await?;
    if let Some(pair) = found {
        let other = if pair.out_id == id {
            pair.in_id
        } else {
            pair.out_id
        };
        join(db, id, other, "person").await?;
        join(db, other, id, "match").await?;
    }
    Ok(())
}

/// A person says that this is not a transfer, and it won't be taken for one again.
pub async fn unmark(db: &mut SqliteConnection, id: i64) -> sqlx::Result<()> {
    release(db, id).await?;
    sqlx::query(
        "UPDATE transactions SET is_transfer = 0, transfer_with = NULL, transfer_by = 'person'
         WHERE id = ?",
    )
    .bind(id)
    .execute(db)
    .await?;
    Ok(())
}
