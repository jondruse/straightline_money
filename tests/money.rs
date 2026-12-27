use jiff::civil::{Date, date};
use sqlx::SqlitePool;
use straightline::{
    accounts::{self, Kind, NewAccount},
    config::Config,
    db, demo,
    import::{self, Incoming, Source, Statement, Summary},
    money::{Currency, Money},
    worth,
};
use tempfile::TempDir;

const TODAY: Date = date(2026, 12, 26);

async fn database() -> (TempDir, SqlitePool) {
    let dir = tempfile::tempdir().unwrap();
    let config = Config {
        data_dir: dir.path().join("data"),
        key_file: dir.path().join("key"),
        bind: "127.0.0.1".into(),
        port: 0,
        public_url: None,
    };
    let pool = db::open(&config).await.unwrap();
    (dir, pool)
}

async fn account(db: &SqlitePool, name: &str, currency: Currency) -> i64 {
    let new = NewAccount {
        name,
        institution: None,
        kind: Kind::Checking,
        currency,
        provider: Some(("test", name)),
    };
    accounts::add(&mut db.acquire().await.unwrap(), &new)
        .await
        .unwrap()
}

fn incoming(id: &str, day: Date, cents: i64, description: &str, pending: bool) -> Incoming {
    Incoming {
        provider_id: id.into(),
        day,
        amount: Money::usd(cents),
        description: description.into(),
        pending,
        category: None,
        raw: format!("{id} {day} {cents} {description} {pending}"),
    }
}

async fn save(db: &SqlitePool, account: i64, batch: &[Incoming]) -> anyhow::Result<Summary> {
    save_from(db, account, batch, "test", true).await
}

async fn save_from(
    db: &SqlitePool,
    account: i64,
    batch: &[Incoming],
    name: &'static str,
    updates: bool,
) -> anyhow::Result<Summary> {
    let statement = Statement {
        source: Source { name, updates },
        transactions: batch.to_vec(),
        balance: None,
        complete_since: None,
    };
    import::import(db, account, &statement).await
}

type Row = (i64, String, i64, String, bool);

async fn rows(db: &SqlitePool) -> Vec<Row> {
    sqlx::query_as("SELECT id, day, amount, description, pending FROM transactions ORDER BY id")
        .fetch_all(db)
        .await
        .unwrap()
}

async fn count(db: &SqlitePool, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(db).await.unwrap()
}

fn summary(added: usize, updated: usize, unchanged: usize) -> Summary {
    Summary {
        added,
        updated,
        unchanged,
    }
}

#[tokio::test]
async fn importing_twice_changes_nothing() {
    let (_dir, db) = database().await;
    let id = account(&db, "a", Currency::USD).await;
    let batch = [
        incoming("1", TODAY, -8412, "Corner Market", false),
        // The same purchase twice in a day is two purchases, because the IDs differ.
        incoming("2", TODAY, -8412, "Corner Market", false),
    ];
    let first = save(&db, id, &batch).await.unwrap();
    assert_eq!(first, summary(2, 0, 0));
    let before = rows(&db).await;
    let again = save(&db, id, &batch).await.unwrap();
    assert_eq!(again, summary(0, 0, 2));
    assert_eq!(rows(&db).await, before);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM imported_records").await, 2);
}

#[tokio::test]
async fn the_same_id_in_two_accounts_is_two_transactions() {
    let (_dir, db) = database().await;
    for name in ["a", "b"] {
        let id = account(&db, name, Currency::USD).await;
        let batch = [incoming("1", TODAY, -100, "x", false)];
        let done = save(&db, id, &batch).await.unwrap();
        assert_eq!(done, summary(1, 0, 0));
    }
}

#[tokio::test]
async fn a_pending_transaction_that_posts_updates_the_same_entry() {
    let (_dir, db) = database().await;
    let id = account(&db, "a", Currency::USD).await;
    let before = date(2026, 12, 23);
    let pending = incoming("1", before, -5000, "Noodle House", true);
    save(&db, id, std::slice::from_ref(&pending)).await.unwrap();
    // With a tip, and the same ID.
    let posted = incoming("1", TODAY, -6240, "Noodle House", false);
    let done = save(&db, id, &[posted]).await.unwrap();
    assert_eq!(done, summary(0, 1, 0));
    let expected = (1, "2026-12-26".into(), -6240, "Noodle House".into(), false);
    assert_eq!(rows(&db).await, std::slice::from_ref(&expected));
    // Both originals are kept, and a late pending copy doesn't undo the posting.
    assert_eq!(count(&db, "SELECT COUNT(*) FROM imported_records").await, 2);
    let late = save(&db, id, &[pending]).await.unwrap();
    assert_eq!(late, summary(0, 0, 1));
    assert_eq!(rows(&db).await, [expected]);
}

#[tokio::test]
async fn posting_under_a_new_id_still_updates_the_same_entry() {
    let (_dir, db) = database().await;
    let id = account(&db, "a", Currency::USD).await;
    let before = date(2026, 12, 24);
    let pending = incoming("p1", before, -4630, "Fuel Stop", true);
    let posted = incoming("t1", TODAY, -4630, "FUEL STOP", false);
    save(&db, id, std::slice::from_ref(&pending)).await.unwrap();
    let done = save(&db, id, std::slice::from_ref(&posted)).await.unwrap();
    assert_eq!(done, summary(0, 1, 0));
    // Either ID now leads to the one entry.
    let both = save(&db, id, &[posted, pending]).await.unwrap();
    assert_eq!(both, summary(0, 0, 2));
    assert_eq!(rows(&db).await.len(), 1);
}

#[tokio::test]
async fn similar_purchases_are_not_merged() {
    let (_dir, db) = database().await;
    let id = account(&db, "a", Currency::USD).await;
    let old = incoming("p0", date(2026, 12, 1), -500, "Coffee", true);
    let pending = incoming("p1", date(2026, 12, 25), -500, "Coffee", true);
    save(&db, id, &[old, pending.clone()]).await.unwrap();
    // p1 is still there under its own ID, and p0 is too old, so t1 is a third coffee.
    let posted = incoming("t1", TODAY, -500, "Coffee", false);
    let done = save(&db, id, &[posted, pending]).await.unwrap();
    assert_eq!(done, summary(1, 0, 1));
    let other = [
        incoming("t2", TODAY, -500, "Tea", false),
        incoming("t3", TODAY, -501, "Coffee", false),
    ];
    let done = save(&db, id, &other).await.unwrap();
    assert_eq!(done, summary(2, 0, 0));
}

#[tokio::test]
async fn a_batch_with_a_bad_transaction_saves_nothing() {
    let (_dir, db) = database().await;
    let id = account(&db, "a", Currency::USD).await;
    let good = incoming("1", TODAY, -100, "x", false);
    let mut euros = incoming("2", TODAY, -100, "x", false);
    euros.amount.currency = "EUR".parse().unwrap();
    let nameless = incoming("", TODAY, -100, "x", false);
    for bad in [euros, nameless] {
        let result = save(&db, id, &[good.clone(), bad]).await;
        assert!(result.is_err());
    }
    assert!(rows(&db).await.is_empty());
}

#[tokio::test]
async fn the_database_itself_refuses_fractions_and_wrong_currencies() {
    let (_dir, db) = database().await;
    account(&db, "a", Currency::USD).await;
    for sql in [
        "INSERT INTO balances VALUES (1, '2026-12-26', 10.5, 'USD')",
        "INSERT INTO balances VALUES (1, '2026-12-26', 10, 'EUR')",
        "INSERT INTO balances VALUES (1, '2026-02-30', 10, 'USD')",
        "INSERT INTO balances VALUES (1, 'yesterday', 10, 'USD')",
        "INSERT INTO balances VALUES (9, '2026-12-26', 10, 'USD')",
    ] {
        assert!(sqlx::query(sql).execute(&db).await.is_err(), "{sql}");
    }
    sqlx::query("INSERT INTO balances VALUES (1, '2026-12-26', 10, 'USD')")
        .execute(&db)
        .await
        .unwrap();
}

#[tokio::test]
async fn net_worth_uses_each_accounts_latest_balance_and_keeps_currencies_apart() {
    let (_dir, db) = database().await;
    let euro: Currency = "EUR".parse().unwrap();
    let (a, b) = (
        account(&db, "a", Currency::USD).await,
        account(&db, "b", Currency::USD).await,
    );
    let (c, off) = (
        account(&db, "c", euro).await,
        account(&db, "off", Currency::USD).await,
    );
    let mut conn = db.acquire().await.unwrap();
    for (id, day, money) in [
        (a, date(2026, 12, 1), Money::usd(100)),
        (a, date(2026, 12, 20), Money::usd(250)),
        (b, date(2026, 12, 5), Money::usd(-75)),
        (c, date(2026, 12, 5), Money::new(40, euro)),
        (off, date(2026, 12, 5), Money::usd(9999)),
    ] {
        accounts::set_balance(&mut conn, id, day, money)
            .await
            .unwrap();
    }
    assert!(
        accounts::set_balance(&mut conn, c, TODAY, Money::usd(1))
            .await
            .is_err()
    );
    drop(conn);
    sqlx::query("UPDATE accounts SET tracked = 0 WHERE id = ?")
        .bind(off)
        .execute(&db)
        .await
        .unwrap();
    let all = worth::load(&db).await.unwrap();
    let total = |currency, day| worth::total(&all, currency, day).minor;
    assert_eq!((total(Currency::USD, TODAY), total(euro, TODAY)), (175, 40));
    // One that wasn't known yet counts with its first balance, so it doesn't look like a loss.
    assert_eq!(total(Currency::USD, date(2026, 12, 2)), 25);
    let since = worth::since(&all, Currency::USD);
    assert_eq!(since, Some(date(2026, 12, 1)));
}

#[tokio::test]
async fn the_demo_household_matches_the_designs() {
    let (_dir, db) = database().await;
    let added = demo::fill(&db, TODAY).await.unwrap();
    let all = worth::load(&db).await.unwrap();
    let total = worth::total(&all, Currency::USD, TODAY);
    assert_eq!(total.to_string(), "$184,320.00");
    let saved = count(&db, "SELECT COUNT(*) FROM transactions").await;
    assert_eq!(added as i64, saved);
    assert!(saved > 150, "{saved}");
    let starts: String = sqlx::query_scalar("SELECT MIN(day) FROM transactions")
        .fetch_one(&db)
        .await
        .unwrap();
    assert!(starts.as_str() >= "2026-09-27", "{starts}");

    let stream: Vec<(String, i64)> = sqlx::query_as(
        "SELECT day, amount FROM transactions WHERE description = 'StreamBox' ORDER BY day DESC",
    )
    .fetch_all(&db)
    .await
    .unwrap();
    assert_eq!(stream[0], ("2026-12-23".into(), -1799));
    assert_eq!(stream[1], ("2026-11-23".into(), -1599));

    assert!(demo::fill(&db, TODAY).await.is_err(), "it was added twice");
    let again = count(&db, "SELECT COUNT(*) FROM transactions").await;
    assert_eq!(again, saved);
}

#[tokio::test]
async fn the_demo_household_adds_up_on_any_day() {
    // Including a leap day and the ends of months.
    for today in [
        TODAY,
        date(2028, 2, 29),
        date(2027, 3, 31),
        date(2027, 1, 1),
        date(2027, 7, 15),
    ] {
        let (_dir, db) = database().await;
        demo::fill(&db, today).await.unwrap();
        // Each day's change in balance is that day's transactions.
        let wrong = count(
            &db,
            "SELECT COUNT(*) FROM balances b JOIN balances p
               ON p.account_id = b.account_id AND p.day = date(b.day, '-1 day')
             WHERE b.amount - p.amount <> (SELECT COALESCE(SUM(amount), 0) FROM transactions t
               WHERE t.account_id = b.account_id AND t.day = b.day)",
        )
        .await;
        assert_eq!(wrong, 0, "{today}");
        let impossible = count(
            &db,
            "SELECT COUNT(*) FROM balances JOIN accounts ON accounts.id = account_id
             WHERE (kind IN ('checking', 'savings') AND amount < 0)
                OR (kind IN ('credit_card', 'mortgage') AND amount > 0)",
        )
        .await;
        assert_eq!(impossible, 0, "{today}");
        // Money moved between accounts leaves one and arrives in the other.
        let moved = count(
            &db,
            "SELECT SUM(amount) FROM transactions
             WHERE description LIKE 'Transfer %' OR description LIKE '%Card Payment'
                OR description = 'Payment, thank you'",
        )
        .await;
        assert_eq!(moved, 0, "{today}");
    }
}

#[tokio::test]
async fn the_same_transaction_from_two_sources_is_one_entry() {
    let (_dir, db) = database().await;
    let id = account(&db, "a", Currency::USD).await;
    let day = date(2026, 12, 20);
    let synced = [
        incoming("s1", day, -500, "Corner Coffee", false),
        incoming("s2", day, -500, "Corner Coffee", false),
        incoming("s3", day, -900, "Taqueria Luna", false),
    ];
    save(&db, id, &synced).await.unwrap();
    let before = rows(&db).await;
    // The file words things differently, and has one more coffee.
    let file = [
        incoming("f1", day, -500, "CORNER COFFEE #12", false),
        incoming("f2", day, -500, "CORNER COFFEE #12", false),
        incoming("f3", day, -500, "CORNER COFFEE #12", false),
        incoming("f4", day, -900, "TAQUERIA", false),
    ];
    let done = save_from(&db, id, &file, "csv", false).await.unwrap();
    assert_eq!(done, summary(1, 0, 3));
    assert_eq!(rows(&db).await[..3], before, "a file changed an entry");
    // Either source can send everything again.
    let done = save_from(&db, id, &file, "csv", false).await.unwrap();
    assert_eq!(done, summary(0, 0, 4));
    let done = save(&db, id, &synced).await.unwrap();
    assert_eq!(done, summary(0, 0, 3));
}
