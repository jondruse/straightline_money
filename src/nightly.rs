//! A copy of the database every night. Old ones make room for new ones.

use std::{fs, time::Duration};

use anyhow::{Context, Result};
use jiff::{ToSpan, ZonedDateTime};
use sqlx::SqlitePool;

use crate::{
    config::Config,
    db::{self, Backup},
};

/// The hour it happens, in the server's time zone. If the server is off then, it catches up.
const HOUR: i8 = 3;
pub const KEPT: usize = 14;
const TICK: Duration = Duration::from_secs(5 * 60);
/// After this many hours without one, something is wrong.
const LATE_HOURS: i64 = 48;
/// Tells these apart from copies that people made, which are never deleted.
const ENDING: &str = "-nightly";

fn is_nightly(backup: &Backup) -> bool {
    backup.name.ends_with(&format!("{ENDING}.db"))
}

pub async fn run(db: SqlitePool, config: Config) {
    loop {
        if let Err(error) = tick(&db, &config, &ZonedDateTime::now()).await {
            eprintln!("error: could not make the nightly backup: {error:#}");
        }
        tokio::time::sleep(TICK).await;
    }
}

/// Makes a copy if there is none since last night, then deletes the oldest ones.
pub async fn tick(db: &SqlitePool, config: &Config, now: &ZonedDateTime) -> Result<()> {
    let mut last_night = now
        .date()
        .at(HOUR, 0, 0, 0)
        .to_zoned_datetime(now.time_zone().clone())?;
    if last_night > *now {
        last_night = last_night.checked_sub(1.day())?;
    }
    let due = last_night.timestamp().as_second();
    let all = db::backups(config)?;
    if all.iter().any(|b| is_nightly(b) && b.made_at >= due) {
        return Ok(());
    }
    db::back_up_as(db, config, ENDING).await?;
    for old in db::backups(config)?
        .iter()
        .filter(|b| is_nightly(b))
        .skip(KEPT)
    {
        let path = config.backups().join(&old.name);
        fs::remove_file(&path).with_context(|| format!("could not delete {}", path.display()))?;
    }
    Ok(())
}

/// Whether nights have gone by without a copy.
pub fn is_late(backups: &[Backup]) -> bool {
    let newest = backups.iter().find(|b| is_nightly(b));
    newest.is_none_or(|b| b.made_at < crate::now() - LATE_HOURS * 60 * 60)
}
