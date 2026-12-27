use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result, bail};
use sqlx::{
    SqlitePool,
    migrate::{Migrate, Migrator},
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous},
};

use crate::config::Config;

pub static MIGRATOR: Migrator = sqlx::migrate!();

/// Creates the data folder if needed, opens the database, and brings it up to date.
pub async fn open(config: &Config) -> Result<SqlitePool> {
    create_private_dir(&config.data_dir)?;
    create_private_dir(&config.backups())?;
    let pool = connect(&config.database(), true).await?;
    migrate(&pool, &MIGRATOR, &config.backups()).await?;
    Ok(pool)
}

/// Opens a database that must already exist, without changing its schema.
pub async fn open_existing(config: &Config) -> Result<SqlitePool> {
    connect(&config.database(), false).await
}

async fn connect(path: &Path, create: bool) -> Result<SqlitePool> {
    let options = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(create)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Full)
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(5));
    SqlitePoolOptions::new()
        .max_connections(4)
        .connect_with(options)
        .await
        .with_context(|| format!("could not open the database at {}", path.display()))
}

/// Runs pending migrations. A database that already holds data is copied to `backups` first,
/// and nothing is migrated if that copy fails. Returns the path of the copy, if one was made.
pub async fn migrate(
    pool: &SqlitePool,
    migrator: &Migrator,
    backups: &Path,
) -> Result<Option<PathBuf>> {
    let mut conn = pool.acquire().await?;
    conn.ensure_migrations_table(&migrator.table_name).await?;
    let applied: HashSet<i64> = conn
        .list_applied_migrations(&migrator.table_name)
        .await?
        .iter()
        .map(|m| m.version)
        .collect();
    drop(conn);

    if let Some(unknown) = applied.iter().find(|v| !migrator.version_exists(**v)) {
        bail!(
            "this database was last used by a newer version of Straightline (it has migration \
             {unknown}). Run that version, or restore a backup from {}",
            backups.display()
        );
    }
    let pending = migrator.iter().any(|m| !applied.contains(&m.version));
    let mut copy = None;
    if pending && let Some(latest) = applied.iter().max() {
        copy = Some(back_up(pool, backups, *latest, "").await?);
    }
    migrator
        .run(pool)
        .await
        .context("could not update the database")?;
    Ok(copy)
}

/// Copies the database while it's in use, and returns the path of the copy.
pub async fn back_up_now(pool: &SqlitePool, config: &Config) -> Result<PathBuf> {
    back_up_as(pool, config, "").await
}

/// The same, with an ending for the file's name.
pub async fn back_up_as(pool: &SqlitePool, config: &Config, ending: &str) -> Result<PathBuf> {
    let version: Option<i64> = sqlx::query_scalar("SELECT MAX(version) FROM _sqlx_migrations")
        .fetch_one(pool)
        .await?;
    create_private_dir(&config.backups())?;
    back_up(pool, &config.backups(), version.unwrap_or(0), ending).await
}

/// A copy of the database that was made earlier.
pub struct Backup {
    pub name: String,
    /// Unix seconds.
    pub made_at: i64,
    pub size: u64,
}

/// The copies in the backups folder, newest first.
pub fn backups(config: &Config) -> Result<Vec<Backup>> {
    let mut all = Vec::new();
    for file in fs::read_dir(config.backups())? {
        let file = file?;
        let name = file.file_name().to_string_lossy().into_owned();
        if name.starts_with("straightline-v") && name.ends_with(".db") {
            let about = file.metadata()?;
            let made = about.modified()?.duration_since(std::time::UNIX_EPOCH)?;
            all.push(Backup {
                name,
                made_at: made.as_secs().try_into()?,
                size: about.len(),
            });
        }
    }
    all.sort_by(|a, b| (b.made_at, &b.name).cmp(&(a.made_at, &a.name)));
    Ok(all)
}

async fn back_up(pool: &SqlitePool, backups: &Path, version: i64, ending: &str) -> Result<PathBuf> {
    let time = jiff::Timestamp::now().strftime("%Y%m%dT%H%M%S%3fZ");
    let path = backups.join(format!("straightline-v{version}-{time}{ending}.db"));
    // It only gets its real name once it is whole, so half a copy never looks like a backup.
    let part = path.with_extension("part");
    let target = part.to_str().context("the backup path is not UTF-8")?;
    // VACUUM INTO writes one consistent file, even while the database is in use.
    let written = sqlx::query("VACUUM INTO ?")
        .bind(target)
        .execute(pool)
        .await;
    if written.is_err() {
        let _ = fs::remove_file(&part);
    }
    written
        .with_context(|| format!("could not write a backup to {target}, so nothing was changed"))?;
    make_private(&part, 0o600)?;
    fs::File::open(&part)?.sync_all()?;
    fs::rename(&part, &path)?;
    Ok(path)
}

pub fn create_private_dir(path: &Path) -> Result<()> {
    if path.is_dir() {
        return Ok(());
    }
    fs::create_dir_all(path)
        .with_context(|| format!("could not create the folder {}", path.display()))?;
    make_private(path, 0o700)
}

fn make_private(path: &Path, mode: u32) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode))
            .with_context(|| format!("could not set permissions on {}", path.display()))?;
    }
    let _ = (path, mode);
    Ok(())
}

pub async fn setting(pool: &SqlitePool, key: &str) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("SELECT value FROM settings WHERE key = ?")
        .bind(key)
        .fetch_optional(pool)
        .await
}

pub async fn set_setting(pool: &SqlitePool, key: &str, value: &str) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO settings (key, value) VALUES (?, ?)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
    )
    .bind(key)
    .bind(value)
    .execute(pool)
    .await?;
    Ok(())
}
