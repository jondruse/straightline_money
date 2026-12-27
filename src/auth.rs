//! Passwords, sessions, codes and CSRF tokens.

use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};

use anyhow::{Result, anyhow};
use argon2::{
    Argon2,
    password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};
use sqlx::{SqliteExecutor, SqlitePool};
use subtle::ConstantTimeEq;
use tokio::sync::Semaphore;

use crate::now;

pub const MIN_PASSWORD: usize = 12;
/// Long enough for any passphrase, short enough that hashing can't be abused.
pub const MAX_PASSWORD: usize = 256;

const DAY: i64 = 24 * 60 * 60;
pub const SESSION_SECONDS: i64 = 30 * DAY;

/// 256 random bits, as text.
pub fn random_token() -> String {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).expect("the system has no random numbers");
    URL_SAFE_NO_PAD.encode(bytes)
}

/// No 0, O, 1, I or L, because people read these codes off a terminal.
const CODE_LETTERS: &[u8; 31] = b"23456789ABCDEFGHJKMNPQRSTUVWXYZ";
const CODE_LENGTH: usize = 8;

/// A code such as `K7QM-2FXD`, with about 40 random bits.
pub fn random_code() -> String {
    let mut code = String::new();
    while code.len() < CODE_LENGTH {
        let mut byte = [0];
        getrandom::fill(&mut byte).expect("the system has no random numbers");
        // 248 is the largest multiple of 31 in a byte. Skipping the rest keeps letters equally likely.
        if byte[0] < 248 {
            code.push(CODE_LETTERS[usize::from(byte[0] % 31)].into());
        }
    }
    code.insert(CODE_LENGTH / 2, '-');
    code
}

/// Accepts a code typed in lower case, or with spaces, or without its dash.
pub fn tidy_code(typed: &str) -> String {
    let mut code: String = typed
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_uppercase())
        .collect();
    if code.len() == CODE_LENGTH {
        code.insert(CODE_LENGTH / 2, '-');
    }
    code
}

pub fn same(a: &str, b: &str) -> bool {
    a.as_bytes().ct_eq(b.as_bytes()).into()
}

fn sha256(parts: &[&str]) -> Vec<u8> {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update(part.as_bytes());
    }
    hash.finalize().to_vec()
}

/// The form token that goes with a browser's secret cookie.
pub fn csrf_token(cookie: &str) -> String {
    URL_SAFE_NO_PAD.encode(sha256(&["straightline-csrf:", cookie]))
}

/// Hashes and checks passwords, away from the async threads and a few at a time.
pub struct Passwords {
    slots: Semaphore,
    /// Checked when a username doesn't exist, so that answer takes as long as any other.
    decoy: String,
}

impl Passwords {
    pub fn new() -> Result<Self> {
        Ok(Self {
            slots: Semaphore::new(2),
            decoy: hash_password(&random_token())?,
        })
    }

    pub async fn hash(&self, password: String) -> Result<String> {
        let _slot = self.slots.acquire().await?;
        tokio::task::spawn_blocking(move || hash_password(&password)).await?
    }

    pub async fn matches(&self, password: String, hash: Option<String>) -> Result<bool> {
        let _slot = self.slots.acquire().await?;
        let known = hash.is_some();
        let hash = hash.unwrap_or_else(|| self.decoy.clone());
        let ok = tokio::task::spawn_blocking(move || {
            PasswordHash::new(&hash).is_ok_and(|parsed| {
                Argon2::default()
                    .verify_password(password.as_bytes(), &parsed)
                    .is_ok()
            })
        })
        .await?;
        Ok(ok && known)
    }
}

/// Argon2id with the crate's defaults, which follow the OWASP recommendation.
pub fn hash_password(password: &str) -> Result<String> {
    Ok(Argon2::default()
        .hash_password(password.as_bytes())
        .map_err(|e| anyhow!("could not hash the password: {e}"))?
        .to_string())
}

pub fn password_problem(password: &str) -> Option<String> {
    let length = password.chars().count();
    if length < MIN_PASSWORD {
        Some(format!("Use at least {MIN_PASSWORD} characters."))
    } else if length > MAX_PASSWORD {
        Some(format!("Use at most {MAX_PASSWORD} characters."))
    } else {
        None
    }
}

/// Slows down guessing. After a few wrong passwords, a username has to wait before the next try.
#[derive(Default)]
pub struct Throttle(Mutex<HashMap<String, Tries>>);

struct Tries {
    count: u32,
    last: Instant,
}

impl Throttle {
    const FREE_TRIES: u32 = 5;
    const FORGET_AFTER: Duration = Duration::from_secs(15 * 60);
    const MOST_NAMES: usize = 10_000;

    /// Counts a try, or says how many seconds are left to wait.
    /// Counting before the password is checked means that parallel guesses can't slip through.
    pub fn start(&self, username: &str) -> Result<(), u64> {
        self.start_at(username, Instant::now())
    }

    fn start_at(&self, username: &str, time: Instant) -> Result<(), u64> {
        let mut names = self.0.lock().unwrap();
        names.retain(|_, t| time.duration_since(t.last) < Self::FORGET_AFTER);
        let name = username.to_lowercase();
        if !names.contains_key(&name) && names.len() >= Self::MOST_NAMES {
            return Err(60);
        }
        let tries = names.entry(name).or_insert(Tries {
            count: 0,
            last: time,
        });
        if tries.count >= Self::FREE_TRIES {
            let doublings = (tries.count - Self::FREE_TRIES).min(4);
            let wait = Duration::from_secs(30 << doublings).min(Duration::from_secs(300));
            let left = wait.saturating_sub(time.duration_since(tries.last));
            if !left.is_zero() {
                return Err(left.as_secs().max(1));
            }
        }
        tries.count += 1;
        tries.last = time;
        Ok(())
    }

    pub fn succeed(&self, username: &str) {
        self.0.lock().unwrap().remove(&username.to_lowercase());
    }
}

#[derive(Clone, Debug, sqlx::FromRow)]
pub struct User {
    pub id: i64,
    pub name: String,
    pub username: String,
}

/// What the database keeps of a session, so that nobody can use a stolen copy of it.
pub(crate) fn session_hash(token: &str) -> Vec<u8> {
    sha256(&[token])
}

/// Starts a session and returns the value for its cookie.
pub async fn start_session(db: impl SqliteExecutor<'_>, user_id: i64) -> sqlx::Result<String> {
    let token = random_token();
    sqlx::query("INSERT INTO sessions (token_hash, user_id, expires_at) VALUES (?, ?, ?)")
        .bind(session_hash(&token))
        .bind(user_id)
        .bind(now() + SESSION_SECONDS)
        .execute(db)
        .await?;
    Ok(token)
}

pub struct Session {
    pub user: User,
    /// True when the expiry was just moved forward, so the cookie should be too.
    pub renewed: bool,
}

/// Finds who a session cookie belongs to. Sessions in use are extended, at most once a day.
pub async fn find_session(db: &SqlitePool, token: &str) -> sqlx::Result<Option<Session>> {
    #[derive(sqlx::FromRow)]
    struct Row {
        #[sqlx(flatten)]
        user: User,
        expires_at: i64,
    }
    let hash = session_hash(token);
    let time = now();
    let row: Option<Row> = sqlx::query_as(
        "SELECT users.id, users.name, users.username, sessions.expires_at
         FROM sessions JOIN users ON users.id = sessions.user_id
         WHERE sessions.token_hash = ? AND sessions.expires_at > ?",
    )
    .bind(&hash)
    .bind(time)
    .fetch_optional(db)
    .await?;
    let Some(row) = row else { return Ok(None) };
    let renewed = row.expires_at < time + SESSION_SECONDS - DAY;
    if renewed {
        sqlx::query("UPDATE sessions SET expires_at = ? WHERE token_hash = ?")
            .bind(time + SESSION_SECONDS)
            .bind(&hash)
            .execute(db)
            .await?;
    }
    Ok(Some(Session {
        user: row.user,
        renewed,
    }))
}

pub async fn end_session(db: &SqlitePool, token: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM sessions WHERE token_hash = ? OR expires_at <= ?")
        .bind(session_hash(token))
        .bind(now())
        .execute(db)
        .await?;
    Ok(())
}

/// How many other browsers this person is signed in with.
pub async fn other_sessions(db: &SqlitePool, user_id: i64, token: &str) -> sqlx::Result<i64> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM sessions WHERE user_id = ? AND token_hash <> ? AND expires_at > ?",
    )
    .bind(user_id)
    .bind(session_hash(token))
    .bind(now())
    .fetch_one(db)
    .await
}

pub async fn end_other_sessions(db: &SqlitePool, user_id: i64, token: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM sessions WHERE user_id = ? AND token_hash <> ?")
        .bind(user_id)
        .bind(session_hash(token))
        .execute(db)
        .await?;
    Ok(())
}

pub async fn password_hash(db: &SqlitePool, user_id: i64) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("SELECT password_hash FROM users WHERE id = ?")
        .bind(user_id)
        .fetch_optional(db)
        .await
}

/// Saves a new password, ends every session, and returns a new one for the browser that asked.
pub async fn change_password(db: &SqlitePool, user_id: i64, hash: &str) -> sqlx::Result<String> {
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query("UPDATE users SET password_hash = ? WHERE id = ?")
        .bind(hash)
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM sessions WHERE user_id = ?")
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    let token = start_session(&mut *tx, user_id).await?;
    tx.commit().await?;
    Ok(token)
}

/// Sets a new password and signs that person out everywhere. Returns false if nobody has that username.
pub async fn reset_password(db: &SqlitePool, username: &str, password: &str) -> Result<bool> {
    let hash = hash_password(password)?;
    let mut tx = db.begin().await?;
    let id: Option<i64> =
        sqlx::query_scalar("UPDATE users SET password_hash = ? WHERE username = ? RETURNING id")
            .bind(hash)
            .bind(username)
            .fetch_optional(&mut *tx)
            .await?;
    let Some(id) = id else { return Ok(false) };
    sqlx::query("DELETE FROM sessions WHERE user_id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_look_like_the_design_and_survive_retyping() {
        for _ in 0..200 {
            let code = random_code();
            assert_eq!(code.len(), 9);
            assert_eq!(&code[4..5], "-");
            let retyped = format!(" {} ", code.to_lowercase().replace('-', " "));
            assert_eq!(tidy_code(&retyped), code);
        }
        assert_ne!(random_code(), random_code());
    }

    #[test]
    fn passwords_are_hashed_with_argon2id_and_a_salt() {
        let a = hash_password("correct horse battery").unwrap();
        let b = hash_password("correct horse battery").unwrap();
        assert!(a.starts_with("$argon2id$"));
        assert!(!a.contains("horse"));
        assert_ne!(a, b);
    }

    #[test]
    fn guessing_gets_slower_and_a_wait_is_enough_to_try_again() {
        let throttle = Throttle::default();
        let start = Instant::now();
        for _ in 0..5 {
            assert!(throttle.start_at("jon", start).is_ok());
        }
        assert_eq!(throttle.start_at("JON", start), Err(30));
        assert!(throttle.start_at("sam", start).is_ok());
        let later = start + Duration::from_secs(31);
        assert!(throttle.start_at("jon", later).is_ok());
        assert_eq!(throttle.start_at("jon", later), Err(60));
        throttle.succeed("Jon");
        assert!(throttle.start_at("jon", later).is_ok());
    }
}
