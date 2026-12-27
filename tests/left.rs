mod common;

use axum::http::StatusCode;
use common::Server;
use jiff::{
    ToSpan,
    civil::{Date, date},
};
use sqlx::SqlitePool;
use straightline::{
    accounts::{self, Kind, NewAccount},
    demo,
    goals::{self, Details},
    import::{self, Incoming, Source, Statement},
    left::{self, Left, Until},
    money::{Currency, Money},
    recurring,
};

const TODAY: Date = date(2026, 12, 26);

async fn account(db: &SqlitePool, name: &str, kind: Kind) -> i64 {
    let new = NewAccount {
        name,
        institution: None,
        kind,
        currency: Currency::USD,
        provider: None,
    };
    accounts::add(&mut db.acquire().await.unwrap(), &new)
        .await
        .unwrap()
}

async fn save(db: &SqlitePool, account: i64, all: &[(Date, i64, &str)]) {
    let make = |(day, cents, payee): &(Date, i64, &str)| {
        let id = format!("{day} {cents} {payee}");
        Incoming {
            provider_id: id.clone(),
            day: *day,
            amount: Money::usd(*cents),
            description: (*payee).into(),
            pending: false,
            category: None,
            raw: id,
        }
    };
    let statement = Statement {
        source: Source {
            name: "test",
            updates: true,
        },
        transactions: all.iter().map(make).collect(),
        balance: None,
        complete_since: None,
    };
    import::import(db, account, &statement).await.unwrap();
}

async fn balance(db: &SqlitePool, account: i64, day: Date, cents: i64) {
    let set = accounts::enter_balance(db, account, day, Money::usd(cents)).await;
    assert!(set.unwrap());
}

async fn load(db: &SqlitePool, today: Date, until: Until) -> Left {
    let items = recurring::load(db).await.unwrap();
    left::load(db, &items, today, until).await.unwrap().unwrap()
}

fn line(left: &Left, words: &str) -> i64 {
    let lines = &left.sum.as_ref().unwrap().lines;
    lines
        .iter()
        .find(|l| l.words == words)
        .map_or(0, |l| l.minor)
}

fn check(left: &Left) {
    let sum = left.sum.as_ref().unwrap();
    let lines: i64 = sum.lines.iter().map(|l| l.minor).sum();
    assert_eq!(sum.left, sum.held + lines);
}

/// A month apart, ending on a day.
fn monthly(last: Date, cents: i64, payee: &str) -> Vec<(Date, i64, &str)> {
    let day = |n: i64| last.saturating_sub(n.months());
    (0..4).rev().map(|n| (day(n), cents, payee)).collect()
}

#[tokio::test]
async fn counts_what_leaves_checking_before_payday() {
    let server = Server::start().await;
    let db = &server.app.db;
    demo::fill(db, TODAY).await.unwrap();
    let left = load(db, TODAY, Until::Payday).await;
    check(&left);
    assert_eq!(left.payday, Some(date(2027, 1, 5)));
    assert_eq!((left.end, left.days), (date(2027, 1, 4), 10));
    let sum = left.sum.as_ref().unwrap();
    assert_eq!((sum.accounts.len(), sum.held), (1, 648_022));
    // The list has what the sum has, and nothing twice.
    let counted: i64 = left
        .coming
        .iter()
        .filter(|c| c.aside.is_none())
        .map(|c| c.amount.minor)
        .sum();
    assert_eq!(counted, sum.left - sum.held);
    assert!(line(&left, "Bills and subscriptions") < -215_000);
    assert_eq!(line(&left, "Money coming in"), 0);
    // The card pays for this one. The card payment comes after payday.
    let news = left.coming.iter().find(|c| c.name.contains("News Daily"));
    assert_eq!(news.unwrap().aside.as_deref(), Some("on Cash Back Card"));
    assert!(left.has_card_bills());
    assert_eq!(line(&left, "Card payments"), 0);
    let pay = left.coming.iter().find(|c| c.name == "Paycheck");
    assert!(pay.is_none());
    assert!(left.later_card.is_some() && left.owed == 128_460 + 15_562);
}

#[tokio::test]
async fn a_month_counts_pay_transfers_and_card_payments() {
    let server = Server::start().await;
    let db = &server.app.db;
    demo::fill(db, TODAY).await.unwrap();
    let today = date(2027, 1, 1);
    for (id, cents) in [(1, 433_022), (4, -100_000)] {
        // As if the bank had sent it that day.
        let mut db = db.acquire().await.unwrap();
        accounts::set_balance(&mut db, id, today, Money::usd(cents))
            .await
            .unwrap();
    }
    let left = load(db, today, Until::Month).await;
    check(&left);
    assert_eq!(left.end, date(2027, 1, 31));
    assert_eq!(line(&left, "Money coming in"), 840_000);
    assert_eq!(line(&left, "Transfers to savings"), -140_000);
    assert!(line(&left, "Card payments") < 0 && left.pays_card);
    assert!(left.later_card.is_none());
}

#[tokio::test]
async fn a_dip_before_pay_is_what_can_be_spent() {
    let server = Server::start().await;
    let db = &server.app.db;
    let checking = account(db, "Checking", Kind::Checking).await;
    save(
        db,
        checking,
        &monthly(date(2026, 12, 10), -90_000, "Oak Rent"),
    )
    .await;
    save(
        db,
        checking,
        &monthly(date(2026, 12, 20), 300_000, "Paycheck"),
    )
    .await;
    let today = date(2027, 1, 2);
    balance(db, checking, today, 100_000).await;
    let left = load(db, today, Until::Month).await;
    check(&left);
    let sum = left.sum.as_ref().unwrap();
    assert_eq!(sum.left, 310_000);
    assert_eq!(sum.lowest, Some((date(2027, 1, 10), 10_000)));
    assert_eq!(sum.safe(), 10_000);
    let left = load(db, today, Until::Payday).await;
    assert_eq!(left.end, date(2027, 1, 19));
    let sum = left.sum.as_ref().unwrap();
    assert_eq!((sum.left, sum.lowest), (10_000, None));
    assert_eq!(left.a_day(), Some(Money::usd(10_000 / 18)));

    // Pay that is late isn't money yet.
    let today = date(2027, 1, 21);
    balance(db, checking, today, 10_000).await;
    let left = load(db, today, Until::Month).await;
    let sum = left.sum.as_ref().unwrap();
    assert_eq!(line(&left, "Money coming in"), 0);
    assert_eq!(sum.late_pay.as_ref().unwrap().day, date(2027, 1, 20));
}

#[tokio::test]
async fn planned_savings_come_out_first() {
    let server = Server::start().await;
    let db = &server.app.db;
    let checking = account(db, "Checking", Kind::Checking).await;
    let trip = account(db, "Trip money", Kind::Checking).await;
    balance(db, checking, TODAY, 100_000).await;
    balance(db, trip, TODAY, 50_000).await;
    let goal = |name: &str, by_day, account_id| Details {
        name: name.into(),
        target: Money::usd(150_000),
        by_day,
        account_id,
    };
    let by = Some(date(2027, 2, 26));
    let all = [
        goal("Trip", by, Some(trip)),
        goal("Bike", by, None),
        goal("Someday", None, None),
    ];
    for goal in &all {
        goals::save(db, None, goal).await.unwrap();
    }
    let left = load(db, TODAY, Until::Payday).await;
    check(&left);
    // No pay is known, so it's the six days to the end of the month.
    assert_eq!((left.until, left.days), (Until::Month, 6));
    let sum = left.sum.as_ref().unwrap();
    // The goal's own account isn't spending money.
    assert_eq!(sum.held, 100_000);
    assert_eq!(left.kept, ["Trip money"]);
    assert_eq!(line(&left, "For Trip"), -10_000);
    assert_eq!(line(&left, "For Bike"), -15_000);
    assert_eq!(line(&left, "For Someday"), 0);
    assert_eq!(sum.left, 75_000);
}

#[tokio::test]
async fn old_news_is_brought_up_to_date() {
    let server = Server::start().await;
    let db = &server.app.db;
    demo::fill(db, TODAY).await.unwrap();
    let left = load(db, date(2027, 1, 9), Until::Payday).await;
    check(&left);
    let sum = left.sum.as_ref().unwrap();
    assert_eq!(sum.old, Some(TODAY));
    // The pay from the 5th has probably come.
    assert_eq!(line(&left, "Money coming in"), 420_000);
    assert!(line(&left, "Everyday spending since then") < 0);
}

#[tokio::test]
async fn home_asks_for_a_balance_and_then_shows_what_is_left() {
    let server = Server::start().await;
    let mut jon = server.ready().await;
    let db = &server.app.db;
    let today = jiff::ZonedDateTime::now().date();
    let checking = account(db, "Checking", Kind::Checking).await;
    let last = today.saturating_sub(10.days());
    save(db, checking, &monthly(last, 300_000, "Paycheck")).await;
    save(
        db,
        checking,
        &monthly(today.saturating_sub(25.days()), -4_000, "Oak Internet"),
    )
    .await;
    let home = jon.get("/").await;
    assert!(home.body.contains("What’s in Checking today?"));
    assert!(home.body.contains("Coming up"));
    let day = today.to_string();
    let path = format!("/accounts/{checking}/balance");
    let fields = |amount| [("balance", amount), ("day", day.as_str()), ("back", "home")];
    let wrong = jon.submit("/", &path, &fields("lots")).await;
    assert_eq!(wrong.status, StatusCode::UNPROCESSABLE_ENTITY);
    let saved = jon.submit("/", &path, &fields("1,000")).await;
    assert_eq!(saved.location(), "/");
    account(db, "Visa", Kind::CreditCard).await;
    let home = jon.get("/").await.body;
    assert!(home.contains("Visa</a> isn’t counted yet"));
    assert!(home.contains("Not counted yet, because there’s no balance"));
    assert!(home.contains("Left to spend before payday"));
    assert!(home.contains("$960.00"));

    // The choice is remembered, and nothing else can be put in the cookie.
    let month = jon.get("/?until=month").await;
    assert!(month.set_cookies()[0].starts_with("straightline_until=month;"));
    assert!(jon.get("/").await.body.contains("this month</h2>"));
    assert!(jon.get("/?until=x%0d%0aSet").await.set_cookies().is_empty());
    let payday = jon.get("/?until=payday").await.body;
    assert!(payday.contains("before payday</h2>"));
}
