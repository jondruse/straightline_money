//! Balances by hand, net worth and spending over time.

mod common;

use axum::http::StatusCode;
use common::{Browser, Server};
use jiff::{ToSpan, civil::Date};
use sqlx::SqlitePool;
use straightline::{accounts, demo, money::Currency, months, spending::Spending, worth};

fn today() -> Date {
    jiff::ZonedDateTime::now().date()
}

async fn add(jon: &mut Browser, name: &str, kind: &str, balance: &str) {
    let fields = [("name", name), ("kind", kind), ("balance", balance)];
    let page = jon.submit("/accounts/new", "/accounts/new", &fields).await;
    assert_eq!(page.location(), "/accounts");
}

async fn held(db: &SqlitePool, name: &str) -> Option<i64> {
    let all = accounts::list_all(db).await.unwrap();
    let found = all.into_iter().find(|a| a.name == name).unwrap();
    found.balance.map(|b| b.minor)
}

/// A checking account with 100.00 out ten days ago and 30.00 out three days ago.
async fn imported(jon: &mut Browser) {
    let day = |ago: i64| today().saturating_sub(ago.days()).strftime("%m/%d/%Y");
    let csv = format!(
        "Date,Description,Amount\n{},CORNER MARKET,-100.00\n{},FUEL STOP,-30.00\n",
        day(10),
        day(3)
    );
    let path = jon.upload("a.csv", csv.as_bytes()).await;
    let path = path.location().to_owned();
    let fields = [
        ("account0", "new"),
        ("name0", "My Checking"),
        ("kind0", "checking"),
        ("go", "yes"),
    ];
    jon.submit(&path, &path, &fields).await.location();
}

#[tokio::test]
async fn an_imported_account_gets_a_balance_by_hand() {
    let server = Server::start().await;
    let db = &server.app.db;
    let mut jon = server.ready().await;
    imported(&mut jon).await;
    // Every page says what is missing, and where to add it.
    for path in ["/overview", "/plan", "/accounts", "/calendar", "/net-worth"] {
        let page = jon.get(path).await;
        assert!(page.body.contains(r#"href="/accounts/1""#), "{path}");
    }
    assert!(jon.get("/accounts/1").await.body.contains("No balance yet"));

    let far = today().saturating_add(1.day()).to_string();
    let ago = |n: i64| today().saturating_sub(n.days()).to_string();
    let (five, now) = (ago(5), today().to_string());
    for (balance, day) in [
        ("", &now),
        ("lots", &now),
        ("10", &far),
        ("10", &"x".into()),
    ] {
        let fields = [("balance", balance), ("day", day.as_str())];
        let page = jon
            .submit("/accounts/1", "/accounts/1/balance", &fields)
            .await;
        assert_eq!(
            page.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{balance} {day}"
        );
    }
    // It held 500.00 five days ago, and 30.00 left after that.
    let fields = [("balance", "$500.00"), ("day", five.as_str())];
    let done = jon
        .submit("/accounts/1", "/accounts/1/balance", &fields)
        .await;
    assert_eq!(done.location(), "/accounts/1");
    assert_eq!(held(db, "My Checking").await, Some(47_000));
    let all = worth::load(db).await.unwrap();
    let on = |n: i64| worth::total(&all, Currency::USD, today().saturating_sub(n.days())).minor;
    assert_eq!(
        (on(20), on(10), on(5), on(3)),
        (60_000, 50_000, 50_000, 47_000)
    );

    assert!(jon.get("/overview").await.body.contains("$470"));
    assert!(jon.get("/net-worth?range=1m").await.body.contains("$600"));
    let calendar = jon.get("/calendar").await;
    assert!(calendar.body.contains("My Checking at its lowest"));
    assert!(!calendar.body.contains("No forecast"));

    let path = format!("/accounts/1/balance/{five}/delete");
    jon.submit("/accounts/1", &path, &[]).await.location();
    assert_eq!(held(db, "My Checking").await, None);
    // It has transactions, so it can't be deleted by accident.
    let page = jon.submit("/accounts/1", "/accounts/1/delete", &[]).await;
    assert_eq!(page.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn a_running_balance_in_a_file_is_used() {
    let server = Server::start().await;
    let mut jon = server.ready().await;
    let csv =
        "Date,Description,Amount,Balance\n01/03/2026,A,-96.00,904.00\n01/05/2026,B,-4.00,900.00\n";
    let path = jon.upload("a.csv", csv.as_bytes()).await;
    let path = path.location().to_owned();
    assert!(
        jon.get(&path)
            .await
            .body
            .contains("Balance $900.00 on January 5")
    );
    let fields = [
        ("account0", "new"),
        ("name0", "Mine"),
        ("kind0", "checking"),
        ("go", "yes"),
    ];
    jon.submit(&path, &path, &fields).await.location();
    assert_eq!(held(&server.app.db, "Mine").await, Some(90_000));
}

#[tokio::test]
async fn accounts_can_be_added_by_hand() {
    let server = Server::start().await;
    let db = &server.app.db;
    let mut jon = server.ready().await;
    add(&mut jon, "House", "property", "390,000").await;
    add(&mut jon, "Mortgage", "mortgage", "250000").await;
    add(&mut jon, "Card", "credit_card", "120.50").await;
    assert_eq!(held(db, "Mortgage").await, Some(-25_000_000));
    assert_eq!(held(db, "Card").await, Some(-12_050));
    let all = worth::load(db).await.unwrap();
    let total = worth::total(&all, Currency::USD, today()).minor;
    assert_eq!(total, 13_987_950);
    let page = jon.get("/net-worth").await;
    for words in ["Property", "Loans", "Credit cards", "$139,880"] {
        assert!(page.body.contains(words), "{words}");
    }

    let bad = [("name", " "), ("kind", "other"), ("balance", "x")];
    let page = jon.submit("/accounts/new", "/accounts/new", &bad).await;
    assert_eq!(page.status, StatusCode::UNPROCESSABLE_ENTITY);
    let name = [("name", "Lake <house>")];
    jon.submit("/accounts/1", "/accounts/1/rename", &name)
        .await
        .location();
    assert!(
        jon.get("/accounts")
            .await
            .body
            .contains("Lake &#60;house&#62;")
    );
    let gone = jon.submit("/accounts/1", "/accounts/1/delete", &[]).await;
    assert_eq!(gone.location(), "/accounts");
    assert_eq!(jon.get("/accounts/1").await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_banks_balance_cannot_be_changed_by_hand() {
    let server = Server::start().await;
    let db = &server.app.db;
    let mut jon = server.ready().await;
    add(&mut jon, "Synced", "checking", "100").await;
    sqlx::raw_sql(
        "INSERT INTO connections (id, provider, access, created_at, next_at)
         VALUES (1, 'simplefin', x'00', 0, 32503680000000);
         UPDATE accounts SET connection_id = 1",
    )
    .execute(db)
    .await
    .unwrap();
    let now = today().to_string();
    let fields = [("balance", "5"), ("day", now.as_str())];
    let page = jon
        .submit("/accounts/1", "/accounts/1/balance", &fields)
        .await;
    assert_eq!(page.status, StatusCode::FORBIDDEN);
    let path = format!("/accounts/1/balance/{now}/delete");
    jon.submit("/accounts/1", &path, &[]).await;
    let page = jon.submit("/accounts/1", "/accounts/1/delete", &[]).await;
    assert_eq!(page.status, StatusCode::FORBIDDEN);
    assert_eq!(held(db, "Synced").await, Some(10_000));
}

#[tokio::test]
async fn spending_adds_up_by_month_and_category() {
    let server = Server::start().await;
    let db = &server.app.db;
    let mut jon = server.ready().await;
    let empty = jon.get("/spending").await;
    assert!(empty.body.contains("Nothing to show yet"));
    demo::fill(db, today()).await.unwrap();

    let spending = Spending::load(db).await.unwrap();
    let start = months::first(today()).saturating_sub(1.month());
    let end = start.last_of_month();
    let total = spending.spent(start, end, None);
    assert!(spending.recurring(start, end) > 100_000);
    assert!(total > 50_000, "{total}");
    let parts = spending.by_category(start, end);
    assert_eq!(parts.iter().map(|p| p.1).sum::<i64>(), total);
    for (id, minor) in &parts {
        assert_eq!(spending.spent(start, end, Some(*id)), *minor);
    }
    // Card payments and moves between accounts are neither spent nor earned.
    let (moved, all): (i64, i64) = sqlx::query_as(
        "SELECT COALESCE(SUM(amount) FILTER (WHERE is_transfer), 0), SUM(amount)
         FROM transactions JOIN accounts ON accounts.id = account_id
             AND accounts.kind <> 'mortgage'
         WHERE day BETWEEN ? AND ?",
    )
    .bind(start.to_string())
    .bind(end.to_string())
    .fetch_one(db)
    .await
    .unwrap();
    assert_eq!(
        spending.came_in(start, end) - spending.recurring(start, end) - total,
        all - moved
    );

    let month = start.strftime("%Y-%m");
    let page = jon.get(&format!("/spending?month={month}")).await;
    assert!(page.body.contains(&spending.money(total).to_string()));
    let id = parts[0].0.unwrap();
    let one = jon
        .get(&format!("/spending?month={month}&category={id}"))
        .await;
    assert!(one.body.contains(&spending.money(parts[0].1).to_string()));
    let home = jon.get("/overview?range=1y").await;
    assert!(home.body.contains("Spending in "));
    // Anything else in the address is ignored.
    for path in [
        "/spending?month=1800-01&category=none",
        "/spending?month=x&category=999",
        "/net-worth?range=all",
        "/net-worth?range=x",
    ] {
        assert_eq!(jon.get(path).await.status, StatusCode::OK, "{path}");
    }
}
