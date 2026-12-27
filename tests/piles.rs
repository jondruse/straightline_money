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
    money::{Currency, Money},
    piles::{Period, Piles, When},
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

/// A month apart, ending on a day.
fn monthly(last: Date, cents: i64, payee: &str) -> Vec<(Date, i64, &str)> {
    let day = |n: i64| last.saturating_sub(n.months());
    (0..4).rev().map(|n| (day(n), cents, payee)).collect()
}

async fn load(db: &SqlitePool, today: Date) -> Piles {
    let mut conn = db.acquire().await.unwrap();
    recurring::refresh(&mut conn).await.unwrap();
    drop(conn);
    Piles::load(db, today).await.unwrap()
}

fn find(now: &Period, name: &str) -> Vec<(Date, When, i64)> {
    let all = now.allocated.iter().filter(|a| a.name.contains(name));
    all.map(|a| (a.day, a.when, a.minor)).collect()
}

fn check(now: &Period) {
    assert_eq!(
        now.left(),
        now.came_in() - now.total_allocated() - now.total_spent()
    );
}

#[tokio::test]
async fn pay_goes_into_two_piles() {
    let server = Server::start().await;
    let db = &server.app.db;
    // Neither has a balance, and neither needs one.
    let checking = account(db, "Checking", Kind::Checking).await;
    let card = account(db, "Visa", Kind::CreditCard).await;
    let pay = date(2026, 12, 18);
    let paid: Vec<(Date, i64, &str)> = (0..8)
        .map(|n| (pay.saturating_sub((n * 14).days()), 285_000, "ACH PAYROLL"))
        .collect();
    save(db, checking, &paid).await;
    save(
        db,
        checking,
        &monthly(date(2026, 12, 2), -165_000, "Court Rent"),
    )
    .await;
    save(
        db,
        checking,
        &monthly(date(2026, 12, 20), -6_000, "Oak Internet"),
    )
    .await;
    save(db, card, &monthly(date(2026, 11, 28), -1_500, "Streamly")).await;
    save(
        db,
        checking,
        &[
            (date(2026, 12, 17), -9_999, "SHOES BEFORE PAY"),
            (date(2026, 12, 19), -4_000, "TOY STORE"),
            (date(2026, 12, 21), -30_000, "CREDIT CARD PAYMENT"),
        ],
    )
    .await;
    save(
        db,
        card,
        &[
            (date(2026, 12, 21), 30_000, "PAYMENT THANK YOU"),
            (date(2026, 12, 22), -2_500, "NOODLE HOUSE"),
        ],
    )
    .await;
    let piles = load(db, TODAY).await;
    let now = piles.now();
    check(&now);
    assert!(now.by_pay);
    assert_eq!((now.start, now.end), (pay, date(2026, 12, 31)));
    assert_eq!(now.next_pay, Some(date(2027, 1, 1)));
    assert_eq!(now.came_in(), 285_000);
    // Rent comes out of the next pay.
    assert_eq!(find(&now, "Rent"), []);
    let internet = (date(2026, 12, 20), When::Paid, 6_000);
    assert_eq!(find(&now, "Internet"), [internet]);
    let due = (date(2026, 12, 28), When::Due, 1_500);
    assert_eq!(find(&now, "Streamly"), [due]);
    assert_eq!((now.total_allocated(), now.still_due()), (7_500, 1_500));
    // Paying the card isn't spending. What was bought with it is.
    assert_eq!(now.total_spent(), 6_500);
    assert_eq!(now.left(), 285_000 - 7_500 - 6_500);
    assert_eq!(now.days_left(TODAY), 6);
    assert_eq!(now.a_day(TODAY), Some(Money::usd(271_000 / 6)));
    assert_eq!(
        (piles.old(), piles.held()),
        (Some(date(2026, 12, 21)), None)
    );

    let (before, earlier, later) = piles.from(Some(date(2026, 12, 4)));
    check(&before);
    assert_eq!(
        (before.start, before.end),
        (date(2026, 12, 4), date(2026, 12, 17))
    );
    assert_eq!((earlier, later), (Some(date(2026, 11, 20)), Some(pay)));
    assert_eq!(before.total_spent(), 9_999);

    // Until late pay arrives, the period goes on.
    let late = load(db, date(2027, 1, 3)).await.now();
    assert_eq!((late.start, late.end), (pay, date(2027, 1, 3)));
    assert!(late.is_pay_late(date(2027, 1, 3)));
    assert_eq!(find(&late, "Rent").len(), 1);
}

#[tokio::test]
async fn the_demo_adds_up() {
    let server = Server::start().await;
    let db = &server.app.db;
    demo::fill(db, TODAY).await.unwrap();
    let piles = load(db, TODAY).await;
    let now = piles.now();
    check(&now);
    assert_eq!(now.next_pay, Some(date(2027, 1, 5)));
    assert_eq!(now.came_in(), 420_000);
    assert_eq!(piles.held(), Some(648_022));
    assert!(now.allocated.iter().any(|a| a.name.contains("News Daily")));
    let mut days: Vec<Date> = now.allocated.iter().map(|a| a.day).collect();
    days.dedup();
    assert!(days.is_sorted());
    assert!(
        now.allocated
            .iter()
            .all(|a| (now.start..=now.end).contains(&a.day))
    );
}

#[tokio::test]
async fn savings_are_allocated_first() {
    let server = Server::start().await;
    let db = &server.app.db;
    let checking = account(db, "Checking", Kind::Checking).await;
    let trip = account(db, "Trip money", Kind::Checking).await;
    save(db, checking, &[(date(2026, 12, 3), 300_000, "A CLIENT")]).await;
    save(db, trip, &[(date(2026, 12, 4), 1_000, "A GIFT")]).await;
    balance(db, checking, TODAY, 100_000).await;
    balance(db, trip, TODAY, 50_000).await;
    let goal = |name: &str, by_day, account_id| Details {
        name: name.into(),
        target: Money::usd(150_000),
        by_day,
        account_id,
    };
    let by = Some(date(2027, 2, 26));
    for goal in [
        goal("Trip", by, Some(trip)),
        goal("Bike", by, None),
        goal("Someday", None, None),
    ] {
        goals::save(db, None, &goal).await.unwrap();
    }
    let piles = load(db, TODAY).await;
    let now = piles.now();
    check(&now);
    // One payment isn't regular pay, so it's the month.
    assert!(!now.by_pay && now.next_pay.is_none());
    assert_eq!(
        (now.start, now.end),
        (date(2026, 12, 1), date(2026, 12, 31))
    );
    // The goal's own account isn't spending money.
    assert_eq!((now.came_in(), piles.held()), (300_000, Some(100_000)));
    let share = |month: i64| month * 31 / 30;
    assert_eq!(find(&now, "Trip")[0].2, share(50_000));
    assert_eq!(find(&now, "Bike")[0].2, share(75_000));
    assert_eq!(find(&now, "Someday"), []);
}

#[tokio::test]
async fn nothing_known_is_no_trouble() {
    let server = Server::start().await;
    let db = &server.app.db;
    let now = load(db, TODAY).await.now();
    assert_eq!((now.left(), now.a_day(TODAY)), (0, None));
    account(db, "Visa", Kind::CreditCard).await;
    let piles = load(db, TODAY).await;
    assert_eq!((piles.now().left(), piles.held()), (0, None));
}

#[tokio::test]
async fn home_and_budget_show_both_piles() {
    let server = Server::start().await;
    let mut jon = server.ready().await;
    let db = &server.app.db;
    let today = jiff::ZonedDateTime::now().date();
    let checking = account(db, "Checking", Kind::Checking).await;
    let last = today.saturating_sub(10.days());
    save(db, checking, &monthly(last, 300_000, "Paycheck")).await;
    let paid = today.saturating_sub(5.days());
    save(db, checking, &monthly(paid, -4_000, "Oak Internet")).await;
    save(db, checking, &[(today, -1_000, "TOY <STORE>")]).await;
    load(db, today).await;
    let home = jon.get("/").await.body;
    assert!(home.contains("Left to spend until payday"));
    assert!(home.contains("$2,950"));
    let budget = jon.get("/budget").await.body;
    assert!(budget.contains("Oak Internet") && budget.contains("$2,950"));
    assert!(budget.contains("Earlier") && !budget.contains("Later</a>"));
    for odd in ["1999-01-01", "9999-12-31", "x", ""] {
        let page = jon.get(&format!("/budget?from={odd}")).await;
        assert_eq!(page.status, StatusCode::OK, "{odd}");
    }
    // Less in checking than the number says is worth a warning.
    balance(db, checking, today, 50_000).await;
    assert!(jon.get("/").await.body.contains("Checking only has $500"));

    // Old links still work, and lead nowhere else.
    assert_eq!(jon.get("/subscriptions").await.location(), "/recurring");
    assert_eq!(jon.get("/subscriptions/7").await.location(), "/recurring/7");
    let odd = jon.get("/subscriptions/x%2F..").await;
    assert_eq!(odd.location(), "/recurring");
}
