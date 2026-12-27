//! Balances by hand, deleted accounts, income, net worth and spending.

mod common;

use axum::http::StatusCode;
use common::{Browser, Server};
use jiff::{ToSpan, civil::Date};
use sqlx::SqlitePool;
use straightline::{
    accounts, demo,
    income::{self, Why},
    money::Currency,
    months,
    plan::Plan,
    recurring,
    spending::Spending,
    worth,
};

fn today() -> Date {
    jiff::ZonedDateTime::now().date()
}

async fn add(jon: &mut Browser, name: &str, kind: &str, balance: &str) {
    let fields = [("name", name), ("kind", kind), ("balance", balance)];
    let page = jon.submit("/accounts/new", "/accounts/new", &fields).await;
    let to = page.location();
    // A loan has more to fill in, on the plan.
    assert!(to == "/accounts" || (kind == "mortgage" && to.starts_with("/plan?edit=")));
}

const SURE: [(&str, &str); 1] = [("sure", "yes")];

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
    for path in ["/overview", "/plan", "/accounts", "/calendar"] {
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
    // The account counts at the end of each month since its first transaction.
    let page = jon.get("/accounts").await.body;
    assert!(page.contains("Net worth") && page.contains("$470.00"));
    let calendar = jon.get("/calendar").await;
    assert!(calendar.body.contains("My Checking at its lowest"));
    assert!(!calendar.body.contains("No forecast"));

    let path = format!("/accounts/1/balance/{five}/delete");
    jon.submit("/accounts/1", &path, &[]).await.location();
    assert_eq!(held(db, "My Checking").await, None);
    // Only the page that says what goes away can delete it.
    let page = jon.submit("/accounts/1", "/accounts/1/delete", &[]).await;
    assert_eq!(page.status, StatusCode::FORBIDDEN);
    let page = jon.get("/accounts/1/delete").await.body;
    assert!(page.contains("Delete My Checking?") && page.contains("2 transactions, with"));
    assert!(!page.contains("the next sync"));
    let gone = jon.submit("/accounts/1/delete", "/accounts/1/delete", &SURE);
    assert_eq!(gone.await.location(), "/accounts");
    for table in ["accounts", "transactions", "imported_records", "balances"] {
        let count = format!("SELECT COUNT(*) FROM {table}");
        let count: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(count))
            .fetch_one(db)
            .await
            .unwrap();
        assert_eq!(count, 0, "{table}");
    }
    assert_eq!(
        jon.get("/accounts/1/delete").await.status,
        StatusCode::NOT_FOUND
    );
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
    let page = jon.get("/accounts").await;
    let owe = ["You own<b>$390,000</b>", "You owe<b>$250,121</b>"];
    for words in ["Property", "Loans", "Credit cards", "$139,880"]
        .into_iter()
        .chain(owe)
    {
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
    let gone = jon
        .submit("/accounts/1/delete", "/accounts/1/delete", &SURE)
        .await;
    assert_eq!(gone.location(), "/accounts");
    assert_eq!(jon.get("/accounts/1").await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn details_on_the_accounts_page_save_in_place() {
    let server = Server::start().await;
    let db = &server.app.db;
    let mut jon = server.ready().await;
    add(&mut jon, "Lake house", "property", "390000").await;
    add(&mut jon, "Card", "credit_card", "120.50").await;
    let old = today().saturating_sub(40.days());
    sqlx::query("INSERT INTO balances VALUES (1, ?, 30000000, 'USD')")
        .bind(old.to_string())
        .execute(db)
        .await
        .unwrap();
    let page = jon.get("/accounts").await.body;
    assert!(page.contains("Lake house value updated") && page.contains("$90,000 more, in "));

    // What people owe has no minus in its field, and stays a debt when it's saved.
    assert!(page.contains(r#"value="120.50""#));
    let stay = ("stay", "yes");
    let fields = [("balance", "99.5"), stay];
    let saved = jon
        .submit("/accounts", "/accounts/2/balance", &fields)
        .await;
    assert_eq!(saved.location(), "/accounts?open=2#item-2");
    assert_eq!(held(db, "Card").await, Some(-9_950));
    let fields = [("name", "Visa"), stay];
    let saved = jon.submit("/accounts", "/accounts/2/rename", &fields).await;
    assert_eq!(saved.location(), "/accounts?open=2#item-2");
    for (path, field, typed, words) in [
        ("balance", "balance", "lots", "Enter an amount"),
        ("rename", "name", " ", "Enter a name"),
    ] {
        let path = format!("/accounts/2/{path}");
        let page = jon
            .submit("/accounts", &path, &[(field, typed), stay])
            .await;
        assert_eq!(page.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(page.body.contains(words) && page.body.contains(r#"id="accounts""#));
        assert!(
            page.body.contains(&format!(r#"value="{typed}""#)),
            "{typed}"
        );
    }

    // An account that is off stays in the list, but not in the total.
    jon.submit("/accounts", "/accounts/1", &[("kind", "property")])
        .await
        .location();
    let page = jon.get("/accounts").await.body;
    assert!(page.contains("Not counted") && page.contains("You own<b>$0</b>"));
    // Net worth had its own page before. Browsers must not remember that it's gone.
    let old = jon.get("/net-worth").await;
    assert_eq!(old.status, StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(old.location(), "/accounts");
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
    assert_eq!(held(db, "Synced").await, Some(10_000));
}

#[tokio::test]
async fn deleting_an_account_leaves_no_loose_ends() {
    let server = Server::start().await;
    let db = &server.app.db;
    let mut jon = server.ready().await;
    demo::fill(db, today()).await.unwrap();
    recurring::confirm(db).await.unwrap();
    let id = async |name: &str| -> i64 {
        let all = accounts::list(db).await.unwrap();
        all.iter().find(|a| a.name == name).unwrap().id
    };
    let names = async || -> Vec<String> {
        let all = recurring::load(db).await.unwrap();
        all.into_iter().map(|i| i.name).collect()
    };
    let card = id("Cash Back Card").await;
    let page = jon.get(&format!("/accounts/{card}/delete")).await.body;
    assert!(page.contains("StreamBox") && !page.contains("City Water"));
    assert!(names().await.contains(&"StreamBox".into()));
    assert!(accounts::delete(db, card).await.unwrap());
    let left = names().await;
    assert!(!left.contains(&"StreamBox".into()) && left.contains(&"City Water".into()));
    // The other half of its payments is only money that left now.
    let alone: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM transactions WHERE is_transfer = 1 AND transfer_with IS NULL",
    )
    .fetch_one(db)
    .await
    .unwrap();
    assert_eq!(alone, 0);

    let savings = id("Emergency Savings").await;
    let page = jon.get(&format!("/accounts/{savings}/delete")).await.body;
    assert!(page.contains("What you saved for Emergency fund"));
    assert!(accounts::delete(db, savings).await.unwrap());
    let house = id("House").await;
    let page = jon.get(&format!("/accounts/{house}/delete")).await.body;
    assert!(page.contains("The property value of Home Loan"));
    for name in ["House", "Home Loan", "Everyday Checking"] {
        assert!(accounts::delete(db, id(name).await).await.unwrap());
        for path in [
            "/plan",
            "/overview",
            "/recurring",
            "/income",
            "/goals",
            "/calendar",
        ] {
            assert_eq!(jon.get(path).await.status, StatusCode::OK, "{name} {path}");
        }
    }
    assert!(!accounts::delete(db, card).await.unwrap());
}

#[tokio::test]
async fn spending_adds_up() {
    let server = Server::start().await;
    let db = &server.app.db;
    let mut jon = server.ready().await;
    demo::fill(db, today()).await.unwrap();
    let spending = Spending::load(db).await.unwrap();
    let start = months::first(today()).saturating_sub(1.month());
    let end = start.last_of_month();
    // Card payments, moves between accounts and recurring payments aren't part of it.
    let expected: i64 = sqlx::query_scalar(
        "SELECT -SUM(transactions.amount) FROM transactions JOIN accounts ON accounts.id = transactions.account_id
             AND accounts.kind NOT IN ('mortgage', 'loan')
         LEFT JOIN recurring ON recurring.id = transactions.recurring_id
         WHERE transactions.day BETWEEN ? AND ? AND is_transfer = 0 AND transactions.amount < 0
             AND recurring.state IS NOT 'active'",
    )
    .bind(start.to_string())
    .bind(end.to_string())
    .fetch_one(db)
    .await
    .unwrap();
    assert!(expected > 50_000);
    assert_eq!(spending.spent(start, end), expected);
    let home = jon.get("/overview?range=1y").await;
    assert!(home.body.contains("Spending in ") && !home.body.contains("/spending"));
    assert_eq!(jon.get("/spending").await.status, StatusCode::NOT_FOUND);
    for path in ["/overview?range=all", "/overview?range=x"] {
        assert_eq!(jon.get(path).await.status, StatusCode::OK, "{path}");
    }
}

#[tokio::test]
async fn income_is_the_same_as_in_the_plan() {
    let server = Server::start().await;
    let db = &server.app.db;
    let mut jon = server.ready().await;
    assert!(
        jon.get("/income")
            .await
            .body
            .contains("Nothing to show yet")
    );
    demo::fill(db, today()).await.unwrap();
    let load = async || {
        let plan = Plan::load(db, today()).await.unwrap();
        let periods = income::periods(db, &plan).await.unwrap();
        for period in &periods {
            let (same, ..) = plan.from(Some(period.start));
            assert_eq!((same.end, same.came_in()), (period.end, period.total.minor));
        }
        periods
    };
    let periods = load().await;
    assert!(periods.len() > 4);
    assert_eq!(periods[0].total.minor, 420_000);
    let pay = &periods[0].income[0];
    assert_eq!((pay.payee.as_str(), &pay.why), ("Paycheck", &None));
    // Interest stays in savings, which the plan doesn't spend from.
    let mut others = periods.iter().flat_map(|p| &p.others);
    assert!(others.any(|d| d.payee == "Interest" && d.why == Some(Why::Elsewhere)));

    let page = jon.get("/income").await.body;
    assert!(page.contains("Income this pay period") && page.contains("+$4,200.00"));
    let id = periods[1].income[0].id;
    let sum = |all: &[income::Period]| all.iter().map(|p| p.total.minor).sum::<i64>();
    let all = sum(&periods);
    let path = format!("/transactions/{id}");
    assert!(page.contains(&format!("{path}?back=%2Fincome")));
    // A person can say that it's no income, and that it is one after all.
    let shopping: i64 = sqlx::query_scalar("SELECT id FROM categories WHERE look = 'shopping'")
        .fetch_one(db)
        .await
        .unwrap();
    let refund = shopping.to_string();
    for (category, why) in [
        ("transfer", Some(Why::Transfer)),
        (refund.as_str(), Some(Why::Refund("Shopping".into()))),
        ("none", None),
    ] {
        let fields = [("category", category), ("back", "/income")];
        let saved = jon.submit(&path, &path, &fields).await;
        assert_eq!(saved.location(), "/income");
        let after = load().await;
        let mut found = after.iter().flat_map(|p| p.income.iter().chain(&p.others));
        assert_eq!(found.find(|d| d.id == id).unwrap().why, why);
        let less = if why.is_some() { 420_000 } else { 0 };
        assert_eq!(sum(&after), all - less);
    }
    // The same from the page itself, without a visit to the transaction.
    let sent = [("back", "/income?all=yes")];
    let path = format!("/income/{id}");
    for (choice, less) in [("leave-out", 420_000), ("count", 0)] {
        let path = format!("{path}/{choice}");
        let saved = jon.submit("/income", &path, &sent).await;
        assert_eq!(saved.location(), "/income?all=yes");
        assert_eq!(sum(&load().await), all - less, "{choice}");
    }
    let odd = jon.submit("/income", "/income/99999/count", &sent).await;
    assert_eq!(odd.status, StatusCode::FORBIDDEN);
    // Interest in savings can't count, so there is no button for it.
    let others = load().await;
    let mut others = others.iter().flat_map(|p| &p.others);
    let interest = others.find(|d| d.payee == "Interest").unwrap().id;
    let page = jon.get("/income?all=yes").await.body;
    assert!(page.contains(&format!("/transactions/{interest}?back=")));
    assert!(!page.contains(&format!("/income/{interest}/count")));
    for odd in ["open=x", "all=", "open=1999-01-01&all=yes", "page=2"] {
        let page = jon.get(&format!("/income?{odd}")).await;
        assert_eq!(page.status, StatusCode::OK, "{odd}");
    }
}
