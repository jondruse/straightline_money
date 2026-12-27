//! Files that people download from their bank: CSV, and OFX (which QFX files are too).

pub mod csv;
pub mod ofx;

use std::collections::HashMap;

use jiff::civil::Date;
use sha2::{Digest, Sha256};
use sqlx::{SqliteConnection, SqlitePool};

use crate::{
    import::{Incoming, Source},
    money::Money,
    now,
};

pub const MAX_BYTES: usize = 10 * 1024 * 1024;
const KEEP_SECONDS: i64 = 24 * 60 * 60;

pub const CSV: Source = Source {
    name: "csv",
    updates: false,
};
pub const OFX: Source = Source {
    name: "ofx",
    updates: false,
};

/// What reading a file gave: transactions, and the parts that made no sense.
#[derive(Debug, Default)]
pub struct Reading {
    pub transactions: Vec<Incoming>,
    /// The line or entry number, and what is wrong with it.
    pub unread: Vec<(u64, &'static str)>,
}

pub enum Contents {
    Csv(csv::Table),
    Ofx(Vec<ofx::Account>),
}

/// Works out what a file is, by what's inside. File names are often wrong.
pub fn open(bytes: &[u8]) -> Result<Contents, &'static str> {
    if bytes.is_empty() {
        return Err("That file is empty.");
    }
    if bytes.starts_with(b"PK") || bytes.starts_with(&[0xd0, 0xcf, 0x11, 0xe0]) {
        return Err("That’s a spreadsheet. Save it as CSV first, then choose the CSV file.");
    }
    let text = decode(bytes);
    if bytes.starts_with(b"%PDF") || text.contains('\0') {
        return Err("That isn’t a CSV or OFX file. Your bank may call them exports or downloads.");
    }
    if ofx::is_ofx(&text) {
        ofx::read(&text).map(Contents::Ofx)
    } else {
        csv::parse(&text).map(Contents::Csv)
    }
}

/// Banks use UTF-8 or, in older systems, Windows-1252. A byte order mark settles it.
fn decode(bytes: &[u8]) -> String {
    if let Some((encoding, _)) = encoding_rs::Encoding::for_bom(bytes) {
        return encoding.decode(bytes).0.into_owned();
    }
    match str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) => encoding_rs::WINDOWS_1252.decode(bytes).0.into_owned(),
    }
}

/// Makes IDs for transactions that come without one, from what they say. The second of two equal
/// transactions in a file gets a different ID than the first, and the same one next time.
#[derive(Default)]
struct Ids(HashMap<String, u32>);

impl Ids {
    fn next(&mut self, prefix: &str, day: Date, amount: Money, description: &str) -> String {
        let text = format!("{day}|{}|{description}", amount.minor);
        let seen = self.0.entry(text.clone()).or_default();
        *seen += 1;
        let hash = Sha256::digest(format!("{text}|{seen}"));
        let hex: String = hash[..16].iter().map(|b| format!("{b:02x}")).collect();
        format!("{prefix}-{hex}")
    }
}

/// Single spaces, and never empty.
fn tidy(description: &str) -> String {
    let words: Vec<&str> = description.split_whitespace().collect();
    if words.is_empty() {
        "No description".into()
    } else {
        words.join(" ")
    }
}

pub struct Upload {
    pub id: i64,
    pub file_name: String,
    pub content: Vec<u8>,
}

/// Keeps a file until someone has checked it.
pub async fn keep(db: &SqlitePool, file_name: &str, content: &[u8]) -> sqlx::Result<i64> {
    sqlx::query("DELETE FROM uploads WHERE created_at < ?")
        .bind(now() - KEEP_SECONDS)
        .execute(db)
        .await?;
    sqlx::query_scalar(
        "INSERT INTO uploads (file_name, content, created_at) VALUES (?, ?, ?) RETURNING id",
    )
    .bind(file_name)
    .bind(content)
    .bind(now())
    .fetch_one(db)
    .await
}

pub async fn find(db: &SqlitePool, id: i64) -> sqlx::Result<Option<Upload>> {
    let row: Option<(String, Vec<u8>)> =
        sqlx::query_as("SELECT file_name, content FROM uploads WHERE id = ?")
            .bind(id)
            .fetch_optional(db)
            .await?;
    Ok(row.map(|(file_name, content)| Upload {
        id,
        file_name,
        content,
    }))
}

/// Returns false if it was gone already, such as when a button is pressed twice.
pub async fn discard(db: &mut SqliteConnection, id: i64) -> sqlx::Result<bool> {
    let gone = sqlx::query("DELETE FROM uploads WHERE id = ?")
        .bind(id)
        .execute(db)
        .await?;
    Ok(gone.rows_affected() > 0)
}

/// The account that already has the most of these transactions, if any has some.
pub async fn likely_account(
    db: &SqlitePool,
    transactions: &[Incoming],
) -> sqlx::Result<Option<i64>> {
    let mut counts: HashMap<i64, u32> = HashMap::new();
    // The oldest part of a new download overlaps with the last one, so look evenly across it.
    let step = transactions.len() / 200 + 1;
    for new in transactions.iter().step_by(step) {
        let ids: Vec<i64> = sqlx::query_scalar(
            "SELECT DISTINCT account_id FROM imported_records WHERE provider_id = ?",
        )
        .bind(&new.provider_id)
        .fetch_all(db)
        .await?;
        for id in ids {
            *counts.entry(id).or_default() += 1;
        }
    }
    Ok(counts
        .into_iter()
        .max_by_key(|(id, n)| (*n, -id))
        .map(|(id, _)| id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_is_wrong_with_other_files() {
        for (bytes, words) in [
            (&b""[..], "empty"),
            (b"PK\x03\x04", "spreadsheet"),
            (b"%PDF-1.7", "isn’t a CSV"),
            (b"a\0b\0", "isn’t a CSV"),
            (b"Dear customer,\nthank you.", "transactions"),
        ] {
            let Err(problem) = open(bytes) else {
                panic!("{bytes:?} was accepted")
            };
            assert!(problem.contains(words), "{problem}");
        }
    }

    #[test]
    fn reads_older_encodings() {
        assert_eq!(decode(b"Caf\xe9"), "Café");
        assert_eq!(decode("Café".as_bytes()), "Café");
        assert_eq!(decode(b"\xef\xbb\xbfDate"), "Date");
        assert_eq!(decode(b"\xff\xfeD\0a\0"), "Da");
    }
}
