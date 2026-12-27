//! The people in the household, and invites for the ones who haven't joined yet.

use jiff::{Timestamp, tz::TimeZone};
use sqlx::SqlitePool;

use crate::{
    auth::{self, User},
    now,
};

const INVITE_SECONDS: i64 = 7 * 24 * 60 * 60;

pub async fn has_users(db: &SqlitePool) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM users)")
        .fetch_one(db)
        .await
}

pub async fn users(db: &SqlitePool) -> sqlx::Result<Vec<User>> {
    sqlx::query_as("SELECT id, name, username FROM users ORDER BY id")
        .fetch_all(db)
        .await
}

pub struct NewUser {
    pub name: String,
    pub username: String,
    pub password_hash: String,
}

/// Creates the first login and signs it in. Returns `None` if a login already exists,
/// so two people racing with the setup code can't both win.
pub async fn create_first_user(db: &SqlitePool, new: &NewUser) -> sqlx::Result<Option<String>> {
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    let id: Option<i64> = sqlx::query_scalar(
        "INSERT INTO users (name, username, password_hash, created_at)
         SELECT ?, ?, ?, ? WHERE NOT EXISTS (SELECT 1 FROM users)
         RETURNING id",
    )
    .bind(&new.name)
    .bind(&new.username)
    .bind(&new.password_hash)
    .bind(now())
    .fetch_optional(&mut *tx)
    .await?;
    let Some(id) = id else { return Ok(None) };
    let token = auth::start_session(&mut *tx, id).await?;
    tx.commit().await?;
    Ok(Some(token))
}

#[derive(Clone, Debug, sqlx::FromRow)]
pub struct Invite {
    pub id: i64,
    pub name: String,
    pub code: String,
    pub invited_by: String,
    pub expires_at: i64,
}

impl Invite {
    pub fn expired(&self) -> bool {
        self.expires_at <= now()
    }

    /// Such as "January 2", in the server's time zone.
    pub fn expires_on(&self) -> String {
        Timestamp::from_second(self.expires_at)
            .map(|t| {
                t.to_zoned_datetime(TimeZone::system())
                    .strftime("%B %-d")
                    .to_string()
            })
            .unwrap_or_default()
    }
}

pub async fn invites(db: &SqlitePool) -> sqlx::Result<Vec<Invite>> {
    sqlx::query_as(
        "SELECT invites.id, invites.name, code, users.name AS invited_by, expires_at
         FROM invites JOIN users ON users.id = invited_by ORDER BY invites.id",
    )
    .fetch_all(db)
    .await
}

/// Finds an invite that can still be used.
pub async fn open_invite(db: &SqlitePool, code: &str) -> sqlx::Result<Option<Invite>> {
    sqlx::query_as(
        "SELECT invites.id, invites.name, code, users.name AS invited_by, expires_at
         FROM invites JOIN users ON users.id = invited_by WHERE code = ? AND expires_at > ?",
    )
    .bind(code)
    .bind(now())
    .fetch_optional(db)
    .await
}

pub async fn invite(db: &SqlitePool, by: i64, name: &str) -> sqlx::Result<i64> {
    sqlx::query_scalar(
        "INSERT INTO invites (name, code, invited_by, expires_at) VALUES (?, ?, ?, ?) RETURNING id",
    )
    .bind(name)
    .bind(auth::random_code())
    .bind(by)
    .bind(now() + INVITE_SECONDS)
    .fetch_one(db)
    .await
}

/// Replaces an invite's link with a fresh one. The old link stops working.
pub async fn renew_invite(db: &SqlitePool, id: i64) -> sqlx::Result<()> {
    sqlx::query("UPDATE invites SET code = ?, expires_at = ? WHERE id = ?")
        .bind(auth::random_code())
        .bind(now() + INVITE_SECONDS)
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn cancel_invite(db: &SqlitePool, id: i64) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM invites WHERE id = ?")
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

pub enum Joined {
    /// Holds the value for the new session's cookie.
    Yes(String),
    UsernameTaken,
    LinkUsed,
}

/// Uses up an invite and creates its login, or does neither.
pub async fn join(db: &SqlitePool, code: &str, new: &NewUser) -> sqlx::Result<Joined> {
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    let used = sqlx::query("DELETE FROM invites WHERE code = ? AND expires_at > ?")
        .bind(code)
        .bind(now())
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if used == 0 {
        return Ok(Joined::LinkUsed);
    }
    let id = sqlx::query_scalar(
        "INSERT INTO users (name, username, password_hash, created_at) VALUES (?, ?, ?, ?) RETURNING id",
    )
    .bind(&new.name)
    .bind(&new.username)
    .bind(&new.password_hash)
    .bind(now())
    .fetch_one(&mut *tx)
    .await;
    let id = match id {
        Ok(id) => id,
        Err(sqlx::Error::Database(e)) if e.is_unique_violation() => {
            return Ok(Joined::UsernameTaken);
        }
        Err(e) => return Err(e),
    };
    let token = auth::start_session(&mut *tx, id).await?;
    tx.commit().await?;
    Ok(Joined::Yes(token))
}

/// Takes away someone's login, sessions and calendar link. What the household shares stays.
/// Returns false if they were gone already, or `by` is them or was just removed as well.
pub async fn remove(db: &SqlitePool, id: i64, by: i64) -> sqlx::Result<bool> {
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    let removed = sqlx::query(
        "DELETE FROM users WHERE id = ?1 AND id <> ?2 AND EXISTS (SELECT 1 FROM users WHERE id = ?2)",
    )
    .bind(id)
    .bind(by)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if removed == 0 {
        return Ok(false);
    }
    // Everyone can see every invite link, so a copied one could let them back in.
    sqlx::query("DELETE FROM invites").execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(true)
}

/// Returns false if someone else has that username.
pub async fn rename(
    db: &SqlitePool,
    user_id: i64,
    name: &str,
    username: &str,
) -> sqlx::Result<bool> {
    let done = sqlx::query("UPDATE users SET name = ?, username = ? WHERE id = ?")
        .bind(name)
        .bind(username)
        .bind(user_id)
        .execute(db)
        .await;
    match done {
        Ok(_) => Ok(true),
        Err(sqlx::Error::Database(e)) if e.is_unique_violation() => Ok(false),
        Err(e) => Err(e),
    }
}

pub fn name_problem(name: &str) -> Option<&'static str> {
    if name.is_empty() {
        Some("Enter a name.")
    } else if name.chars().count() > 40 {
        Some("Use at most 40 characters.")
    } else if name.chars().any(char::is_control) {
        Some("Use letters, numbers and spaces.")
    } else {
        None
    }
}

pub fn username_problem(username: &str) -> Option<&'static str> {
    let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_');
    if username.is_empty() {
        Some("Enter a username.")
    } else if username.len() > 32 {
        Some("Use at most 32 characters.")
    } else if !username.chars().all(allowed) {
        Some("Use only letters, numbers, dots, dashes and underscores.")
    } else {
        None
    }
}

/// A first guess at a username, such as "sam" for "Sam".
pub fn suggest_username(name: &str) -> String {
    name.split_whitespace()
        .next()
        .unwrap_or_default()
        .to_lowercase()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(32)
        .collect()
}
