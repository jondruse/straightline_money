use std::{borrow::Cow, fs};

use sqlx::{
    SqlSafeStr, SqlitePool,
    migrate::{Migration, MigrationType, Migrator},
    sqlite::SqliteConnectOptions,
};
use straightline::db;

fn migrator(steps: &[(i64, &'static str)]) -> Migrator {
    Migrator::with_migrations(
        steps
            .iter()
            .map(|(version, sql)| {
                Migration::new(
                    *version,
                    Cow::Borrowed("test"),
                    MigrationType::Simple,
                    sql.into_sql_str(),
                    false,
                )
            })
            .collect(),
    )
}

const ONE: (i64, &str) = (1, "CREATE TABLE things (name TEXT)");
const TWO: (i64, &str) = (2, "ALTER TABLE things ADD COLUMN size INTEGER");
const BROKEN: (i64, &str) = (2, "DROP TABLE things; SELECT nonsense FROM nowhere");

async fn open(path: &std::path::Path) -> SqlitePool {
    let options = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true);
    SqlitePool::connect_with(options).await.unwrap()
}

#[tokio::test]
async fn a_database_with_data_is_backed_up_before_it_changes() {
    let dir = tempfile::tempdir().unwrap();
    let pool = open(&dir.path().join("a.db")).await;
    let first = db::migrate(&pool, &migrator(&[ONE]), dir.path()).await;
    assert_eq!(
        first.unwrap(),
        None,
        "a new database has nothing to back up"
    );
    sqlx::query("INSERT INTO things VALUES ('kept')")
        .execute(&pool)
        .await
        .unwrap();
    let again = db::migrate(&pool, &migrator(&[ONE]), dir.path()).await;
    assert_eq!(again.unwrap(), None, "nothing to change");

    let copy = db::migrate(&pool, &migrator(&[ONE, TWO]), dir.path())
        .await
        .unwrap()
        .expect("no backup was made");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&copy).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    // The backup opens by itself, with the data and the schema from before.
    let old = open(&copy).await;
    let name: String = sqlx::query_scalar("SELECT name FROM things")
        .fetch_one(&old)
        .await
        .unwrap();
    assert_eq!(name, "kept");
    assert!(
        sqlx::query("SELECT size FROM things")
            .fetch_all(&old)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn nothing_changes_if_the_backup_fails() {
    let dir = tempfile::tempdir().unwrap();
    let pool = open(&dir.path().join("a.db")).await;
    db::migrate(&pool, &migrator(&[ONE]), dir.path())
        .await
        .unwrap();
    let missing = dir.path().join("missing");
    let result = db::migrate(&pool, &migrator(&[ONE, TWO]), &missing).await;
    assert!(result.is_err());
    assert!(
        sqlx::query("SELECT size FROM things")
            .fetch_all(&pool)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn a_failed_migration_leaves_the_data_alone() {
    let dir = tempfile::tempdir().unwrap();
    let pool = open(&dir.path().join("a.db")).await;
    db::migrate(&pool, &migrator(&[ONE]), dir.path())
        .await
        .unwrap();
    let result = db::migrate(&pool, &migrator(&[ONE, BROKEN]), dir.path()).await;
    assert!(result.is_err());
    sqlx::query("SELECT name FROM things")
        .fetch_all(&pool)
        .await
        .unwrap();
}

#[tokio::test]
async fn an_older_version_refuses_a_newer_database() {
    let dir = tempfile::tempdir().unwrap();
    let pool = open(&dir.path().join("a.db")).await;
    db::migrate(&pool, &migrator(&[ONE, TWO]), dir.path())
        .await
        .unwrap();
    let error = db::migrate(&pool, &migrator(&[ONE]), dir.path())
        .await
        .unwrap_err();
    assert!(error.to_string().contains("newer version"));
}

#[tokio::test]
async fn a_copy_can_be_made_while_the_database_is_in_use() {
    let dir = tempfile::tempdir().unwrap();
    let config = straightline::config::Config {
        data_dir: dir.path().join("data"),
        key_file: dir.path().join("key"),
        bind: String::new(),
        port: 0,
        public_url: None,
    };
    let db = db::open(&config).await.unwrap();
    db::set_setting(&db, "made-up", "kept").await.unwrap();
    let copy = db::back_up_now(&db, &config).await.unwrap();
    assert!(copy.starts_with(config.backups()));
    db::set_setting(&db, "made-up", "changed").await.unwrap();
    let copied = open(&copy).await;
    let value = db::setting(&copied, "made-up").await.unwrap();
    assert_eq!(value.as_deref(), Some("kept"));
}
