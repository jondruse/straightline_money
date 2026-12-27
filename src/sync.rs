//! Connections to services that send bank data by themselves, and when to ask them.
//!
//! A provider turns what it gets into `Fetched`. Everything after that is the same for all of
//! them: `import::import_in` removes duplicates, and problems are kept to show to people.

use std::{sync::Arc, time::Duration};

use anyhow::{Context, Result};
use jiff::{Timestamp, ToSpan, civil::Date, tz::TimeZone};
use sqlx::{SqliteConnection, SqlitePool};
use tokio::sync::Mutex;

use crate::{
    accounts::{self, Kind, NewAccount},
    import::{self, Statement},
    key::Key,
    money::Currency,
    now, recurring,
    simplefin::{self, Access, Client, Token},
    transfers,
};

const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;
/// About as far back as SimpleFIN goes, in two requests of 44 days.
const HISTORY_DAYS: i64 = 88;
/// Banks can be late, so each sync goes back over the days before the last one.
const OVERLAP: i64 = 10 * DAY;
/// SimpleFIN allows 24 a day. This leaves some for the daily sync and its retries.
const TRIES_A_DAY: i64 = 16;
const PURPOSE: &str = "simplefin access";

/// Why a sync didn't work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    /// The key file isn't the one that this was encrypted with.
    Locked,
    /// Access was turned off, or the token was used before.
    Refused,
    Unpaid,
    Unreachable,
    Unreadable,
}

impl Problem {
    const ALL: [Self; 5] = [
        Self::Locked,
        Self::Refused,
        Self::Unpaid,
        Self::Unreachable,
        Self::Unreadable,
    ];

    /// The name used in the database.
    fn name(self) -> &'static str {
        match self {
            Self::Locked => "locked",
            Self::Refused => "refused",
            Self::Unpaid => "unpaid",
            Self::Unreachable => "unreachable",
            Self::Unreadable => "unreadable",
        }
    }

    /// Only a new token helps with these.
    pub fn needs_token(self) -> bool {
        matches!(self, Self::Locked | Self::Refused)
    }
}

#[derive(Default)]
pub struct Fetched {
    pub banks: Vec<Bank>,
    pub accounts: Vec<FetchedAccount>,
    pub notes: Vec<Note>,
}

pub struct Bank {
    pub provider_id: String,
    pub name: String,
}

pub struct FetchedAccount {
    pub provider_id: String,
    pub bank_id: Option<String>,
    pub name: String,
    /// A guess, for a person to check.
    pub kind: Kind,
    pub currency: Currency,
    pub statement: Statement,
}

/// Something the provider wants people to know.
pub struct Note {
    pub bank_id: Option<String>,
    pub account_id: Option<String>,
    pub needs_sign_in: bool,
    pub message: String,
}

impl Note {
    pub fn plain(message: &str) -> Self {
        Self {
            bank_id: None,
            account_id: None,
            needs_sign_in: false,
            message: message.to_owned(),
        }
    }
}

impl Fetched {
    pub fn add_bank(&mut self, id: &str, name: &str) {
        if self.banks.iter().any(|b| b.provider_id == id) {
            return;
        }
        let name = match name.trim() {
            "" => "Unnamed bank".to_owned(),
            name => name.chars().take(80).collect(),
        };
        self.banks.push(Bank {
            provider_id: id.to_owned(),
            name,
        });
    }

    /// Adds what an earlier part of the same time has. Only the latest balances count.
    pub fn add_older(&mut self, older: Self) {
        for old in older.accounts {
            let mut accounts = self.accounts.iter_mut();
            let Some(account) = accounts.find(|a| a.provider_id == old.provider_id) else {
                self.accounts.push(old);
                continue;
            };
            let statement = &mut account.statement;
            // Something pending can come with both.
            let is_new = |t: &import::Incoming| {
                let mut known = statement.transactions.iter();
                !known.any(|k| k.provider_id == t.provider_id)
            };
            let all = old.statement.transactions.into_iter();
            let missing: Vec<_> = all.filter(is_new).collect();
            statement.transactions.extend(missing);
            let is_complete = statement.complete_since.is_some();
            statement.complete_since = old.statement.complete_since.filter(|_| is_complete);
        }
        for note in older.notes {
            if !self.notes.iter().any(|n| n.message == note.message) {
                self.notes.push(note);
            }
        }
    }

    /// After a problem with an account, a bank or everything, something may be missing there.
    pub fn doubt(&mut self, bank_id: Option<&str>, account_id: Option<&str>) {
        for account in &mut self.accounts {
            let is_it = match (account_id, bank_id) {
                (Some(id), _) => account.provider_id == id,
                (None, Some(id)) => account.bank_id.as_deref() == Some(id),
                (None, None) => true,
            };
            if is_it {
                account.statement.complete_since = None;
            }
        }
    }
}

/// How a request to sync ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Something came back, though maybe with notes.
    Done {
        new_accounts: usize,
    },
    Failed(Problem),
    /// It has been asked too often today.
    TooSoon,
    /// Someone disconnected it.
    Gone,
}

pub struct Syncer {
    db: SqlitePool,
    key: Arc<Key>,
    client: Client,
    /// One at a time, so that nothing is fetched twice.
    busy: Mutex<()>,
}

impl Syncer {
    pub fn new(db: SqlitePool, key: Arc<Key>, client: Client) -> Self {
        Self {
            db,
            key,
            client,
            busy: Mutex::new(()),
        }
    }

    pub fn read_token(&self, text: &str) -> Option<Token> {
        self.client.read_token(text)
    }

    /// Uses up a token and saves the access it gives, in place of an old one if `replace` is set.
    pub async fn connect(
        &self,
        token: Token,
        replace: Option<i64>,
    ) -> Result<std::result::Result<i64, Problem>> {
        let client = self.client.clone();
        let claimed = tokio::task::spawn_blocking(move || client.claim(&token)).await?;
        let access = match claimed {
            Ok(access) => access,
            Err(problem) => return Ok(Err(problem)),
        };
        let sealed = self.key.seal(PURPOSE, access.reveal())?;
        let mut tx = self.db.begin_with("BEGIN IMMEDIATE").await?;
        if let Some(id) = replace {
            let replaced = sqlx::query(
                "UPDATE connections SET access = ?, problem = NULL, failures = 0, next_at = ?
                 WHERE id = ?",
            )
            .bind(&sealed)
            .bind(now())
            .bind(id)
            .execute(&mut *tx)
            .await?;
            if replaced.rows_affected() > 0 {
                sqlx::query("DELETE FROM connection_tries WHERE connection_id = ?")
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
                tx.commit().await?;
                return Ok(Ok(id));
            }
        }
        let id = sqlx::query_scalar(
            "INSERT INTO connections (provider, access, created_at, next_at) VALUES (?, ?, ?, ?)
             RETURNING id",
        )
        .bind(simplefin::SOURCE.name)
        .bind(&sealed)
        .bind(now())
        .bind(now())
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(Ok(id))
    }

    /// Syncs everything that is due, forever.
    pub async fn run(&self) {
        loop {
            if let Err(error) = self.sync_due().await {
                eprintln!("error: could not sync: {error:#}");
            }
            tokio::time::sleep(Duration::from_secs(60)).await;
        }
    }

    pub async fn sync_due(&self) -> Result<()> {
        let due: Vec<i64> = sqlx::query_scalar("SELECT id FROM connections WHERE next_at <= ?")
            .bind(now())
            .fetch_all(&self.db)
            .await?;
        for id in due {
            let _busy = self.busy.lock().await;
            // Someone may have asked for it while this waited.
            let still: Option<i64> =
                sqlx::query_scalar("SELECT id FROM connections WHERE id = ? AND next_at <= ?")
                    .bind(id)
                    .bind(now())
                    .fetch_optional(&self.db)
                    .await?;
            if still.is_some() {
                self.sync_one(id).await?;
            }
        }
        Ok(())
    }

    /// Syncs because a person asked.
    pub async fn sync_now(&self, id: i64) -> Result<Outcome> {
        let _busy = self.busy.lock().await;
        let tries: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM connection_tries WHERE connection_id = ? AND tried_at > ?",
        )
        .bind(id)
        .bind(now() - DAY)
        .fetch_one(&self.db)
        .await?;
        if tries >= TRIES_A_DAY {
            return Ok(Outcome::TooSoon);
        }
        self.sync_one(id).await
    }

    async fn sync_one(&self, id: i64) -> Result<Outcome> {
        // Set first, so that an error here can't make it ask every minute.
        let sealed: Option<Vec<u8>> =
            sqlx::query_scalar("UPDATE connections SET next_at = ? WHERE id = ? RETURNING access")
                .bind(now() + HOUR)
                .bind(id)
                .fetch_optional(&self.db)
                .await?;
        let Some(sealed) = sealed else {
            return Ok(Outcome::Gone);
        };
        let access = self
            .key
            .open(PURPOSE, &sealed)
            .and_then(|text| self.client.read_access(&text));
        let Some(access) = access.map(Arc::new) else {
            return self.fail(id, Problem::Locked).await;
        };
        let everything = Timestamp::now() - (HISTORY_DAYS * 24).hours();
        let since = self
            .start(id)
            .await?
            .map_or(everything, |s| s.max(everything));
        let mut found = match self.fetch(id, &access, since).await? {
            Ok(found) => found,
            Err(problem) => return self.fail(id, problem).await,
        };
        // A new account needs all of its history, not only the latest days.
        if since > everything && self.has_new(&found).await? {
            found = match self.fetch(id, &access, everything).await? {
                Ok(found) => found,
                Err(problem) => return self.fail(id, problem).await,
            };
        }

        let mut tx = self.db.begin_with("BEGIN IMMEDIATE").await?;
        // Whoever disconnected or replaced it meanwhile doesn't want this any more.
        let is_same: Option<i64> =
            sqlx::query_scalar("SELECT id FROM connections WHERE id = ? AND access = ?")
                .bind(id)
                .bind(&sealed)
                .fetch_optional(&mut *tx)
                .await?;
        if is_same.is_none() {
            return Ok(Outcome::Gone);
        }
        let new_accounts = save(&mut tx, id, &found).await?;
        sqlx::query(
            "UPDATE connections SET synced_at = ?, next_at = ?, failures = 0, problem = NULL
             WHERE id = ?",
        )
        .bind(now())
        .bind(now() + DAY + jitter()?)
        .bind(id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(Outcome::Done { new_accounts })
    }

    async fn fetch(
        &self,
        id: i64,
        access: &Arc<Access>,
        since: Timestamp,
    ) -> Result<std::result::Result<Fetched, Problem>> {
        sqlx::query("DELETE FROM connection_tries WHERE tried_at <= ?")
            .bind(now() - DAY)
            .execute(&self.db)
            .await?;
        for _ in 0..simplefin::requests(since) {
            sqlx::query("INSERT INTO connection_tries (connection_id, tried_at) VALUES (?, ?)")
                .bind(id)
                .bind(now())
                .execute(&self.db)
                .await?;
        }
        let (client, access) = (self.client.clone(), access.clone());
        Ok(tokio::task::spawn_blocking(move || client.fetch(&access, since)).await?)
    }

    /// Where to start reading. Nothing means as far back as possible.
    async fn start(&self, id: i64) -> Result<Option<Timestamp>> {
        // A bank without accounts may get some, and an account may never have been complete.
        let is_whole: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM accounts WHERE connection_id = ?1)
                 AND NOT EXISTS (SELECT 1 FROM accounts
                     WHERE connection_id = ?1 AND complete_at IS NULL)
                 AND NOT EXISTS (SELECT 1 FROM banks WHERE connection_id = ?1
                     AND provider_id NOT IN (SELECT bank_id FROM accounts
                         WHERE connection_id = ?1 AND bank_id IS NOT NULL)
                     AND provider_id NOT IN (SELECT bank_id FROM deleted_accounts
                         WHERE bank_id IS NOT NULL))",
        )
        .bind(id)
        .fetch_one(&self.db)
        .await?;
        if !is_whole {
            return Ok(None);
        }
        let (complete, pending): (i64, Option<String>) = sqlx::query_as(
            "SELECT (SELECT MIN(complete_at) FROM accounts WHERE connection_id = ?1),
                 (SELECT MIN(day) FROM transactions
                     JOIN accounts ON accounts.id = account_id
                     WHERE connection_id = ?1 AND pending = 1 AND gone_at IS NULL)",
        )
        .bind(id)
        .fetch_one(&self.db)
        .await?;
        let mut start = Timestamp::from_second(complete - OVERLAP)?;
        // Goes back far enough to see what became of everything that is pending.
        if let Some(day) = pending {
            let day: Date = day.parse()?;
            start = start.min(
                day.yesterday()?
                    .to_zoned_datetime(TimeZone::system())?
                    .timestamp(),
            );
        }
        Ok(Some(start))
    }

    async fn has_new(&self, found: &Fetched) -> Result<bool> {
        for account in &found.accounts {
            let mut db = self.db.acquire().await?;
            let id = find_account(&mut db, &account.provider_id).await?;
            if id.is_none() && !is_deleted(&mut db, &account.provider_id).await? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    async fn fail(&self, id: i64, problem: Problem) -> Result<Outcome> {
        let failures: Option<u32> = sqlx::query_scalar(
            "UPDATE connections SET problem = ?, failures = failures + 1 WHERE id = ?
             RETURNING failures",
        )
        .bind(problem.name())
        .bind(id)
        .fetch_optional(&self.db)
        .await?;
        let Some(failures) = failures else {
            return Ok(Outcome::Gone);
        };
        let wait = match problem {
            // In 1, 2, 4 and 8 hours, and then daily.
            Problem::Unreachable | Problem::Unreadable if failures <= 4 => HOUR << (failures - 1),
            _ => DAY,
        };
        sqlx::query("UPDATE connections SET next_at = ? WHERE id = ?")
            .bind(now() + wait + jitter()? / 4)
            .bind(id)
            .execute(&self.db)
            .await?;
        Ok(Outcome::Failed(problem))
    }
}

/// Up to 40 minutes, so that not every server asks at the same moment.
fn jitter() -> Result<i64> {
    Ok(i64::from(getrandom::u32()? % 2400))
}

async fn find_account(db: &mut SqliteConnection, provider_id: &str) -> sqlx::Result<Option<i64>> {
    sqlx::query_scalar("SELECT id FROM accounts WHERE provider = ? AND provider_id = ?")
        .bind(simplefin::SOURCE.name)
        .bind(provider_id)
        .fetch_optional(db)
        .await
}

/// Whether a person deleted it, so that it stays away.
async fn is_deleted(db: &mut SqliteConnection, provider_id: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM deleted_accounts WHERE provider = ? AND provider_id = ?)",
    )
    .bind(simplefin::SOURCE.name)
    .bind(provider_id)
    .fetch_one(db)
    .await
}

/// Saves what came in, and returns how many accounts are new.
async fn save(db: &mut SqliteConnection, id: i64, found: &Fetched) -> Result<usize> {
    for table in ["banks", "sync_notes"] {
        sqlx::QueryBuilder::<sqlx::Sqlite>::new("DELETE FROM ")
            .push(table)
            .push(" WHERE connection_id = ")
            .push_bind(id)
            .build()
            .execute(&mut *db)
            .await?;
    }
    for bank in &found.banks {
        sqlx::query("INSERT INTO banks (connection_id, provider_id, name) VALUES (?, ?, ?)")
            .bind(id)
            .bind(&bank.provider_id)
            .bind(&bank.name)
            .execute(&mut *db)
            .await?;
    }
    let mut new_accounts = 0;
    let mut own_notes = Vec::new();
    for account in &found.accounts {
        let bank = found
            .banks
            .iter()
            .find(|b| Some(&b.provider_id) == account.bank_id.as_ref());
        let account_id = match find_account(db, &account.provider_id).await? {
            Some(known) => known,
            None if is_deleted(db, &account.provider_id).await? => continue,
            None => {
                new_accounts += 1;
                let new = NewAccount {
                    name: &account.name,
                    institution: bank.map(|b| b.name.as_str()),
                    kind: account.kind,
                    currency: account.currency,
                    provider: Some((simplefin::SOURCE.name, &account.provider_id)),
                };
                accounts::add(db, &new).await?
            }
        };
        sqlx::query("UPDATE accounts SET connection_id = ?, bank_id = ? WHERE id = ?")
            .bind(id)
            .bind(&account.bank_id)
            .bind(account_id)
            .execute(&mut *db)
            .await?;
        if accounts::currency(db, account_id).await? != account.currency {
            own_notes.push(Note {
                account_id: Some(account.provider_id.clone()),
                ..Note::plain(&format!(
                    "{} changed its currency, so it isn’t updated any more.",
                    account.name
                ))
            });
            continue;
        }
        import::import_in(db, account_id, &account.statement).await?;
        if account.statement.complete_since.is_some() {
            sqlx::query("UPDATE accounts SET complete_at = ? WHERE id = ?")
                .bind(now())
                .bind(account_id)
                .execute(&mut *db)
                .await?;
        }
    }
    for note in found.notes.iter().chain(&own_notes) {
        let account_id = match &note.account_id {
            Some(provider_id) if is_deleted(db, provider_id).await? => continue,
            Some(provider_id) => find_account(db, provider_id).await?,
            None => None,
        };
        sqlx::query(
            "INSERT INTO sync_notes (connection_id, bank_id, account_id, needs_sign_in, message)
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(id)
        .bind(&note.bank_id)
        .bind(account_id)
        .bind(note.needs_sign_in)
        .bind(&note.message)
        .execute(&mut *db)
        .await?;
    }
    Ok(new_accounts)
}

/// Forgets a connection. Its accounts stay as they are, and a new connection finds them again.
pub async fn disconnect(db: &SqlitePool, id: i64) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM connections WHERE id = ?")
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

/// Puts a synced account into one that was here before, such as from files, so that it's there
/// only once. Returns false if the two can't be the same.
pub async fn merge(db: &SqlitePool, synced: i64, into: i64) -> Result<bool> {
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    type Row = (
        String,
        String,
        Option<i64>,
        Option<String>,
        Option<i64>,
        Option<String>,
    );
    let row: Option<Row> = sqlx::query_as(
        "SELECT s.provider_id, s.currency, s.connection_id, s.bank_id, s.complete_at, s.institution
         FROM accounts s JOIN accounts i ON i.id = ? AND i.currency = s.currency
         WHERE s.id = ? AND s.provider = ? AND i.provider IS NULL",
    )
    .bind(into)
    .bind(synced)
    .bind(simplefin::SOURCE.name)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((provider_id, code, connection_id, bank_id, complete_at, institution)) = row else {
        return Ok(false);
    };
    let originals: Vec<String> = sqlx::query_scalar(
        "SELECT raw FROM imported_records WHERE id IN (
             SELECT MAX(imported_records.id) FROM imported_records
             JOIN transactions ON transactions.id = transaction_id
             WHERE imported_records.account_id = ? AND source = ? AND gone_at IS NULL
             GROUP BY transaction_id)
         ORDER BY id",
    )
    .bind(synced)
    .bind(simplefin::SOURCE.name)
    .fetch_all(&mut *tx)
    .await?;
    let currency = code.parse()?;
    let transactions = originals
        .iter()
        .map(|raw| {
            simplefin::read_transaction(raw, currency, Timestamp::now(), &TimeZone::system())
                .context("a stored original can't be read")
        })
        .collect::<Result<Vec<_>>>()?;
    let statement = Statement {
        source: simplefin::SOURCE,
        transactions,
        balance: None,
        complete_since: None,
    };
    import::import_in(&mut tx, into, &statement).await?;
    // What people decided in the short time that there were two.
    sqlx::query(
        "UPDATE transactions SET category_id = s.category_id, category_by = 'person'
         FROM transactions s
         WHERE s.account_id = ? AND s.category_by = 'person' AND transactions.account_id = ?
             AND transactions.provider_id = s.provider_id
             AND transactions.category_by IS NOT 'person'",
    )
    .bind(synced)
    .bind(into)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO balances (account_id, day, amount, currency)
         SELECT ?, day, amount, currency FROM balances WHERE account_id = ?
         ON CONFLICT (account_id, day) DO UPDATE SET amount = excluded.amount",
    )
    .bind(into)
    .bind(synced)
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE sync_notes SET account_id = ? WHERE account_id = ?")
        .bind(into)
        .bind(synced)
        .execute(&mut *tx)
        .await?;
    // Only one goal can have the account, so a second one is left without.
    sqlx::query(
        "UPDATE goals SET account_id = ?1 WHERE account_id = ?2
             AND NOT EXISTS (SELECT 1 FROM goals WHERE account_id = ?1)",
    )
    .bind(into)
    .bind(synced)
    .execute(&mut *tx)
    .await?;
    // What is planned for the one that stays comes first.
    sqlx::query("UPDATE OR IGNORE card_plans SET account_id = ? WHERE account_id = ?")
        .bind(into)
        .bind(synced)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE recurring_payees SET account_id = ? WHERE account_id = ?")
        .bind(into)
        .bind(synced)
        .execute(&mut *tx)
        .await?;
    for link in [
        "UPDATE recurring SET loan_id = ? WHERE loan_id = ?",
        "UPDATE transactions SET loan_id = ? WHERE loan_id = ?",
        "UPDATE accounts SET property_id = ? WHERE property_id = ?",
    ] {
        sqlx::query(link)
            .bind(into)
            .bind(synced)
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query("DELETE FROM accounts WHERE id = ?")
        .bind(synced)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE accounts SET provider = ?, provider_id = ?, connection_id = ?, bank_id = ?,
             complete_at = ?, institution = COALESCE(institution, ?), tracked = 1
         WHERE id = ?",
    )
    .bind(simplefin::SOURCE.name)
    .bind(provider_id)
    .bind(connection_id)
    .bind(bank_id)
    .bind(complete_at)
    .bind(institution)
    .bind(into)
    .execute(&mut *tx)
    .await?;
    transfers::find(&mut tx).await?;
    recurring::refresh(&mut tx).await?;
    tx.commit().await?;
    Ok(true)
}

/// A connection, as the accounts page shows it.
pub struct Status {
    pub id: i64,
    pub synced_at: Option<i64>,
    pub next_at: i64,
    pub problem: Option<Problem>,
    pub banks: Vec<BankStatus>,
    /// Messages that aren't about one bank.
    pub notes: Vec<String>,
}

pub struct BankStatus {
    pub name: String,
    pub accounts: i64,
    pub transactions: i64,
    pub oldest: Option<Date>,
    pub needs_sign_in: bool,
    pub messages: Vec<String>,
}

impl Status {
    pub fn needs_someone(&self) -> bool {
        self.banks.iter().any(|b| b.needs_sign_in)
            || matches!(
                self.problem,
                Some(Problem::Locked | Problem::Refused | Problem::Unpaid)
            )
    }
}

pub async fn statuses(db: &SqlitePool) -> Result<Vec<Status>> {
    type Row = (i64, Option<i64>, i64, Option<String>);
    let rows: Vec<Row> =
        sqlx::query_as("SELECT id, synced_at, next_at, problem FROM connections ORDER BY id")
            .fetch_all(db)
            .await?;
    let mut all = Vec::new();
    for (id, synced_at, next_at, problem) in rows {
        let notes: Vec<(Option<String>, bool, String)> = sqlx::query_as(
            "SELECT COALESCE(sync_notes.bank_id, accounts.bank_id), needs_sign_in, message
             FROM sync_notes LEFT JOIN accounts ON accounts.id = account_id
             WHERE sync_notes.connection_id = ? ORDER BY sync_notes.id",
        )
        .bind(id)
        .fetch_all(db)
        .await?;
        type BankRow = (String, String, i64, i64, Option<String>);
        let rows: Vec<BankRow> = sqlx::query_as(
            "SELECT banks.provider_id, banks.name, COUNT(DISTINCT a.id), COUNT(t.id), MIN(t.day)
             FROM banks
             LEFT JOIN accounts a
                 ON a.connection_id = banks.connection_id AND a.bank_id = banks.provider_id
             LEFT JOIN transactions t ON t.account_id = a.id AND t.gone_at IS NULL
             WHERE banks.connection_id = ? GROUP BY banks.provider_id ORDER BY banks.name",
        )
        .bind(id)
        .fetch_all(db)
        .await?;
        let known: Vec<String> = rows.iter().map(|r| r.0.clone()).collect();
        let mut banks = Vec::new();
        for (provider_id, name, accounts, transactions, oldest) in rows {
            let about = || notes.iter().filter(|n| n.0.as_ref() == Some(&provider_id));
            banks.push(BankStatus {
                name,
                accounts,
                transactions,
                oldest: oldest.map(|d| d.parse()).transpose()?,
                needs_sign_in: about().any(|n| n.1),
                messages: about().map(|n| n.2.clone()).collect(),
            });
        }
        all.push(Status {
            id,
            synced_at,
            next_at,
            problem: Problem::ALL
                .into_iter()
                .find(|p| Some(p.name()) == problem.as_deref()),
            banks,
            notes: notes
                .into_iter()
                .filter(|n| n.0.as_ref().is_none_or(|b| !known.contains(b)))
                .map(|n| n.2)
                .collect(),
        });
    }
    Ok(all)
}
