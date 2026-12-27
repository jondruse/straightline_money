//! Alerts, and the email, ntfy and webhook messages that carry them.

mod common;

use axum::http::StatusCode;
use common::{
    Browser, Page, Server,
    inbox::{Inbox, mail_server},
};
use jiff::{
    ToSpan,
    civil::{Date, DateTime},
};
use sqlx::SqlitePool;
use straightline::{
    accounts::{self, Kind, NewAccount},
    alerts::{self, Tell},
    money::Currency,
    send,
};

fn today() -> Date {
    jiff::ZonedDateTime::now().date()
}

fn noon() -> DateTime {
    today().at(12, 0, 0, 0)
}

async fn account(db: &SqlitePool) -> i64 {
    let new = NewAccount {
        name: "Everyday Checking",
        institution: None,
        kind: Kind::Checking,
        currency: Currency::USD,
        provider: None,
    };
    let mut conn = db.acquire().await.unwrap();
    accounts::add(&mut conn, &new).await.unwrap()
}

async fn spend(db: &SqlitePool, account: i64, ago: i64, cents: i64, payee: &str) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO transactions (account_id, day, amount, currency, description, pending,
             created_at) VALUES (?, ?, ?, 'USD', ?, 0, 0) RETURNING id",
    )
    .bind(account)
    .bind(today().saturating_sub(ago.days()).to_string())
    .bind(-cents)
    .bind(payee)
    .fetch_one(db)
    .await
    .unwrap()
}

async fn titles(db: &SqlitePool) -> Vec<String> {
    let mut all = alerts::recent(db, 100).await.unwrap();
    all.reverse();
    all.into_iter().map(|a| a.title).collect()
}

async fn number(db: &SqlitePool, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(db).await.unwrap()
}

async fn add(jon: &mut Browser, fields: &[(&str, &str)]) -> Page {
    let page = format!("/alerts/new?kind={}", fields[0].1);
    jon.submit(&page, "/alerts/new", fields).await
}

async fn add_webhook(jon: &mut Browser, inbox: &Inbox) -> String {
    let url = format!("{}/hook/very-secret", inbox.address);
    let done = add(jon, &[("kind", "webhook"), ("url", &url)]).await;
    done.location().to_owned()
}

const ON: [(&str, &str); 6] = [
    ("over_budget", "on"),
    ("large", "on"),
    ("large_from", "500"),
    ("bills", "on"),
    ("bills_days", "3"),
    ("changes", "on"),
];

#[tokio::test]
async fn a_large_charge_is_told_once() {
    let server = Server::start().await;
    let db = &server.app.db;
    let mut jon = server.ready().await;
    let checking = account(db).await;
    // What was there before nobody has to hear about.
    spend(db, checking, 1, 90_000, "OLD ROOF").await;
    let inbox = Inbox::open().await;
    let tested = add_webhook(&mut jon, &inbox).await;
    assert!(jon.get(&tested).await.body.contains("Test sent."));
    let posts = inbox.take();
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0].0, "hook/very-secret");
    assert_eq!(posts[0].2["event"], "test");

    let id = spend(db, checking, 0, 64_000, "ROOF REPAIR").await;
    spend(db, checking, 0, 49_999, "JUST UNDER").await;
    spend(db, checking, 9, 70_000, "LONG AGO").await;
    let moved = spend(db, checking, 0, 80_000, "TO SAVINGS").await;
    sqlx::query("UPDATE transactions SET is_transfer = 1 WHERE id = ?")
        .bind(moved)
        .execute(db)
        .await
        .unwrap();
    server.app.alerter.tick(noon()).await.unwrap();
    let posts = inbox.take();
    assert_eq!(posts.len(), 1);
    let body = &posts[0].2;
    assert_eq!(body["event"], "alerts");
    assert_eq!(body["title"], "Large charge: $640.00");
    let sent = body["alerts"].as_array().unwrap();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["kind"], "large");
    // Without a known address there is no link to give.
    assert!(sent[0].get("link").is_none());
    server.app.alerter.tick(noon()).await.unwrap();
    assert!(inbox.take().is_empty());

    let page = jon.get("/alerts").await;
    assert!(page.body.contains(&format!("/transactions/{id}")));
    assert!(!page.body.contains("very-secret"));
}

#[tokio::test]
async fn nothing_goes_out_at_night_or_twice_after_a_failure() {
    let server = Server::start().await;
    let db = &server.app.db;
    let mut jon = server.ready().await;
    let checking = account(db).await;
    let inbox = Inbox::open().await;
    add_webhook(&mut jon, &inbox).await;
    inbox.take();
    spend(db, checking, 0, 60_000, "FIRST").await;
    let alerter = &server.app.alerter;
    for hour in [7, 22] {
        alerter.tick(today().at(hour, 59, 0, 0)).await.unwrap();
        assert!(inbox.take().is_empty(), "{hour}");
    }
    inbox.answer(Some(500));
    alerter.tick(noon()).await.unwrap();
    assert_eq!(inbox.take().len(), 1);
    // It waits before it tries again.
    alerter.tick(noon()).await.unwrap();
    assert!(inbox.take().is_empty());
    let page = jon.get("/alerts").await;
    assert!(
        page.body
            .contains("It answered with an error. 1 alert waiting.")
    );

    spend(db, checking, 0, 70_000, "SECOND").await;
    inbox.answer(None);
    sqlx::query("UPDATE alert_destinations SET next_at = 0")
        .execute(db)
        .await
        .unwrap();
    alerter.tick(noon()).await.unwrap();
    let posts = inbox.take();
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0].2["alerts"].as_array().unwrap().len(), 2);
    assert_eq!(number(db, "SELECT COUNT(*) FROM alert_sends").await, 0);

    // Old news is dropped, not sent late.
    inbox.answer(Some(500));
    spend(db, checking, 0, 80_000, "THIRD").await;
    alerter.tick(noon()).await.unwrap();
    inbox.take();
    inbox.answer(None);
    sqlx::raw_sql(
        "UPDATE alert_destinations SET next_at = 0; UPDATE alerts SET created_at = created_at - 300000",
    )
    .execute(db)
    .await
    .unwrap();
    alerter.tick(noon()).await.unwrap();
    assert!(inbox.take().is_empty());
}

#[tokio::test]
async fn ntfy_gets_the_topic_and_token_and_no_redirect() {
    let server = Server::start().await;
    let db = &server.app.db;
    let mut jon = server.ready().await;
    let inbox = Inbox::open().await;
    inbox.answer(Some(307));
    let url = format!("{}/my-topic", inbox.address);
    let fields = [
        ("kind", "ntfy"),
        ("url", url.as_str()),
        ("token", "tk_made_up"),
    ];
    let tested = add(&mut jon, &fields).await.location().to_owned();
    assert!(
        jon.get(&tested)
            .await
            .body
            .contains("It answered with an error.")
    );
    // The token didn't follow to another address.
    let posts = inbox.take();
    assert_eq!(posts.len(), 1);
    let (path, sign_in, body) = &posts[0];
    assert_eq!((path.as_str(), sign_in.as_str()), ("", "Bearer tk_made_up"));
    assert_eq!(body["topic"], "my-topic");
    assert!(!body["message"].as_str().unwrap().is_empty());
    inbox.answer(Some(403));
    jon.submit("/alerts", "/alerts/1/test", &[])
        .await
        .location();
    let page = jon.get("/alerts").await.body;
    assert!(page.contains("It didn’t accept the password or token."));

    // Neither secret is readable in the database or on a page.
    assert!(!page.contains("my-topic") && !page.contains("tk_made_up"));
    let details: Vec<u8> = sqlx::query_scalar("SELECT details FROM alert_destinations")
        .fetch_one(db)
        .await
        .unwrap();
    let text = String::from_utf8_lossy(&details);
    assert!(!text.contains("my-topic") && !text.contains("tk_made_up"));

    jon.submit("/alerts", "/alerts/1/delete", &[])
        .await
        .location();
    assert!(send::destinations(db).await.unwrap().is_empty());
    let gone = jon.submit("/alerts", "/alerts/1/test", &[]).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn email_never_sends_a_password_without_encryption() {
    let server = Server::start().await;
    let db = &server.app.db;
    let mut jon = server.ready().await;
    let (port, said) = mail_server().await;
    let port = port.to_string();
    let fields = |encryption, username| {
        [
            ("kind", "email"),
            ("to", "jon@example.com, sam@example.com"),
            ("from", "money@example.com"),
            ("host", "127.0.0.1"),
            ("port", port.as_str()),
            ("encryption", encryption),
            ("username", username),
            ("password", "made-up-password"),
        ]
    };
    let page = add(&mut jon, &fields("none", "jon")).await;
    assert_eq!(page.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(!page.body.contains("made-up-password"));
    // This server doesn't offer encryption, so nothing goes out.
    let tested = add(&mut jon, &fields("starttls", "jon")).await;
    let page = jon.get(tested.location()).await;
    assert!(page.body.contains("No secure connection."));
    let heard = std::mem::take(&mut *said.lock().unwrap());
    assert!(
        !heard.iter().any(|l| l.starts_with("AUTH") || l == "DATA"),
        "{heard:?}"
    );
    send::remove(db, 1).await.unwrap();

    let tested = add(&mut jon, &fields("none", "")).await;
    let page = jon.get(tested.location()).await;
    assert!(page.body.contains("Test sent."));
    said.lock().unwrap().clear();
    let checking = account(db).await;
    spend(db, checking, 0, 64_000, "ROOF\r\nBCC: x@example.com").await;
    server.app.alerter.tick(noon()).await.unwrap();
    let heard = said.lock().unwrap().join("\n");
    for words in [
        "RCPT TO:<jon@example.com>",
        "RCPT TO:<sam@example.com>",
        "Subject: Large charge: $640.00",
        "from Everyday Checking.",
    ] {
        assert!(heard.contains(words), "{words}: {heard}");
    }
    assert!(!heard.contains("RCPT TO:<x@example.com>"));
}

#[tokio::test]
async fn bills_budgets_and_changes_are_told() {
    let server = Server::start().await;
    let db = &server.app.db;
    let mut jon = server.ready().await;
    let checking = account(db).await;
    // A bill every month that is due in two days.
    let due = today().saturating_add(2.days());
    for months in 1..=5 {
        let day = due.saturating_sub(months.months());
        let ago = straightline::cycles::days_between(day, today());
        spend(db, checking, ago, 8_000, "CITY WATER UTILITY").await;
    }
    let mut conn = db.acquire().await.unwrap();
    straightline::recurring::refresh(&mut conn).await.unwrap();
    drop(conn);
    let month = today().strftime("%Y-%m-01").to_string();
    sqlx::query("INSERT INTO budget_flexible (month, amount, currency) VALUES (?, 10000, 'USD')")
        .bind(month)
        .execute(db)
        .await
        .unwrap();
    alerts::check(db, today(), Tell::Everyone).await.unwrap();
    let all = titles(db).await;
    let day = due.strftime("%B %-d");
    assert_eq!(all, [format!("City Water Utility is due on {day}")]);
    spend(db, checking, 0, 12_500, "TOY STORE").await;
    alerts::check(db, today(), Tell::Everyone).await.unwrap();
    assert_eq!(titles(db).await[1..], ["Flexible spending is over budget"]);
    let body = &alerts::recent(db, 1).await.unwrap()[0].body;
    assert!(body.starts_with("$125 spent of $100 for "), "{body}");

    // A trial's end is a change, unless nobody wants to hear about those.
    let ends = today().saturating_add(2.days()).to_string();
    sqlx::query("UPDATE recurring SET trial_ends = ?")
        .bind(&ends)
        .execute(db)
        .await
        .unwrap();
    let off = [("large_from", "500"), ("bills_days", "3")];
    jon.submit("/alerts", "/alerts", &off).await.location();
    alerts::check(db, today(), Tell::Everyone).await.unwrap();
    assert_eq!(
        titles(db).await.len(),
        3,
        "the old settings got one last look"
    );
    assert!(!alerts::settings(db).await.unwrap().changes);
}

#[tokio::test]
async fn a_lower_limit_does_not_send_old_charges() {
    let server = Server::start().await;
    let db = &server.app.db;
    let mut jon = server.ready().await;
    let checking = account(db).await;
    let inbox = Inbox::open().await;
    add_webhook(&mut jon, &inbox).await;
    inbox.take();
    spend(db, checking, 1, 20_000, "TIRES").await;
    let mut fields = ON;
    fields[2].1 = "$100";
    jon.submit("/alerts", "/alerts", &fields).await.location();
    server.app.alerter.tick(noon()).await.unwrap();
    assert!(inbox.take().is_empty());
    assert_eq!(titles(db).await, ["Large charge: $200.00"]);
    spend(db, checking, 0, 15_000, "BIKE").await;
    server.app.alerter.tick(noon()).await.unwrap();
    assert_eq!(inbox.take().len(), 1);

    for (place, value) in [(2, "0"), (2, "lots"), (4, "31"), (4, "-1")] {
        let mut fields = ON;
        fields[place].1 = value;
        let page = jon.submit("/alerts", "/alerts", &fields).await;
        assert_eq!(page.status, StatusCode::UNPROCESSABLE_ENTITY, "{value}");
    }
    assert_eq!(alerts::settings(db).await.unwrap().large_from, 10_000);
}

#[tokio::test]
async fn bad_addresses_are_refused() {
    let server = Server::start().await;
    let mut jon = server.ready().await;
    for (kind, url) in [
        ("ntfy", "https://ntfy.sh"),
        ("webhook", "file:///etc/passwd"),
        ("webhook", "https://jon:secret@hooks.example/"),
        ("email", ""),
    ] {
        let page = add(&mut jon, &[("kind", kind), ("url", url)]).await;
        assert_eq!(page.status, StatusCode::UNPROCESSABLE_ENTITY, "{url}");
    }
    let db = &server.app.db;
    assert!(send::destinations(db).await.unwrap().is_empty());
}
