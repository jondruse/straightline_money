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
    plan::{self, Choice, Period, Plan, When},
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

async fn load(db: &SqlitePool, today: Date) -> Plan {
    let mut conn = db.acquire().await.unwrap();
    recurring::refresh(&mut conn).await.unwrap();
    drop(conn);
    Plan::load(db, today).await.unwrap()
}

fn find(now: &Period, name: &str) -> Vec<(Date, When, i64)> {
    let all = now
        .allocated
        .iter()
        .chain(&now.savings)
        .filter(|a| a.name.contains(name));
    all.map(|a| (a.day, a.when, a.minor)).collect()
}

fn check(now: &Period) {
    let out = now.total_allocated() + now.saving() + now.pay_down() + now.total_spent();
    assert_eq!(now.left(), now.came_in() - out - now.short());
}

#[tokio::test]
async fn pay_is_planned_until_the_next_payday() {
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
    let plan = load(db, TODAY).await;
    let now = plan.now();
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
    assert_eq!((plan.old(), now.held), (Some(date(2026, 12, 21)), None));
    // The card has no balance, but it's still known what was bought and paid.
    let visa = &now.cards[0];
    assert_eq!((visa.bought, visa.paid, visa.owed), (2_500, 30_000, None));
    assert_eq!((now.paid_ahead(), now.to_pay_cards()), (27_500, 0));

    let (before, earlier, later) = plan.from(Some(date(2026, 12, 4)));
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
    let plan = load(db, TODAY).await;
    let now = plan.now();
    check(&now);
    assert_eq!(now.next_pay, Some(date(2027, 1, 5)));
    assert_eq!(now.came_in(), 420_000);
    assert_eq!(now.held, Some(648_022));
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
async fn goals_are_saved_for_first() {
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
    let plan = load(db, TODAY).await;
    let now = plan.now();
    check(&now);
    // One payment isn't regular pay, so it's the month.
    assert!(!now.by_pay && now.next_pay.is_none());
    assert_eq!(
        (now.start, now.end),
        (date(2026, 12, 1), date(2026, 12, 31))
    );
    // The goal's own account isn't spending money.
    assert_eq!((now.came_in(), now.held), (300_000, Some(100_000)));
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
    let plan = load(db, TODAY).await;
    assert_eq!((plan.now().left(), plan.now().held), (0, None));
}

#[tokio::test]
async fn home_and_the_plan_page_agree() {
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
    assert!(home.contains("Safe to spend until payday"));
    assert!(home.contains("$2,950"));
    let page = jon.get("/plan").await.body;
    assert!(page.contains("Oak Internet") && page.contains("$2,950"));
    assert!(page.contains("Earlier") && !page.contains("Later</a>"));
    for odd in ["1999-01-01", "9999-12-31", "x", ""] {
        let page = jon.get(&format!("/plan?from={odd}")).await;
        assert_eq!(page.status, StatusCode::OK, "{odd}");
    }
    // Less in checking than the number says is worth a warning.
    balance(db, checking, today, 50_000).await;
    assert!(jon.get("/").await.body.contains("$2,450 is held back"));

    // Old links still work, and lead nowhere else.
    assert_eq!(jon.get("/budget").await.location(), "/plan");
    assert_eq!(jon.get("/subscriptions").await.location(), "/recurring");
    assert_eq!(jon.get("/subscriptions/7").await.location(), "/recurring/7");
    let odd = jon.get("/subscriptions/x%2F..").await;
    assert_eq!(odd.location(), "/recurring");
}

/// Pay on December 18, and a card that owed 1,000 before that.
async fn with_a_card(db: &SqlitePool) -> (i64, i64) {
    let checking = account(db, "Checking", Kind::Checking).await;
    let card = account(db, "Visa", Kind::CreditCard).await;
    let paid: Vec<(Date, i64, &str)> = (0..8)
        .map(|n| {
            let day = date(2026, 12, 18).saturating_sub((n * 14).days());
            (day, 200_000, "ACH PAYROLL")
        })
        .collect();
    save(db, checking, &paid).await;
    balance(db, card, date(2026, 12, 17), -100_000).await;
    save(db, card, &[(date(2026, 12, 20), -30_000, "A BIKE")]).await;
    (checking, card)
}

#[tokio::test]
async fn cards_go_down_by_what_people_choose() {
    let server = Server::start().await;
    let db = &server.app.db;
    let (checking, card) = with_a_card(db).await;
    let now = load(db, TODAY).await.now();
    check(&now);
    // The bike counts once. Paying for it takes nothing more.
    assert_eq!((now.pay_down(), now.left()), (0, 170_000));
    assert_eq!(
        (now.older_debt(), now.owed()),
        (Some(100_000), Some(130_000))
    );
    assert_eq!(now.to_pay_cards(), 30_000);
    assert_eq!((now.most_saving(), now.most_pay_down()), (170_000, 100_000));

    let choice = Choice {
        saving: Some(20_000),
        pay_down: 25_000,
    };
    plan::choose(db, now.start, now.currency, choice)
        .await
        .unwrap();
    let now = load(db, TODAY).await.now();
    check(&now);
    assert_eq!((now.left(), now.to_pay_cards()), (125_000, 55_000));

    // Paying that much changes nothing about what's safe to spend.
    save(
        db,
        checking,
        &[(date(2026, 12, 22), -55_000, "VISA PAYMENT")],
    )
    .await;
    save(
        db,
        card,
        &[(date(2026, 12, 23), 55_000, "PAYMENT THANK YOU")],
    )
    .await;
    let plan = load(db, TODAY).await;
    let now = plan.now();
    check(&now);
    assert_eq!((now.left(), now.to_pay_cards()), (125_000, 0));
    let visa = &now.cards[0];
    assert_eq!((visa.owed, visa.change()), (Some(75_000), Some(-25_000)));
    let debt = plan.debt(date(2026, 12, 17));
    assert_eq!(debt.first(), Some(&(date(2026, 12, 17), 100_000)));
    assert_eq!(debt.last(), Some(&(TODAY, 75_000)));

    // The choice goes on, but nobody pays down more than they owe.
    let choice = Choice {
        saving: None,
        pay_down: 500_000,
    };
    plan::choose(db, now.start, now.currency, choice)
        .await
        .unwrap();
    assert_eq!(load(db, TODAY).await.now().pay_down(), 100_000);
    let (before, ..) = load(db, TODAY).await.from(Some(date(2026, 12, 4)));
    assert_eq!(before.choice, Choice::default());
    save(db, checking, &[(date(2027, 1, 1), 200_000, "ACH PAYROLL")]).await;
    let next = load(db, date(2027, 1, 2)).await.now();
    assert_eq!((next.start, next.pay_down()), (date(2027, 1, 1), 75_000));
}

#[tokio::test]
async fn nothing_is_safe_that_checking_does_not_have() {
    let server = Server::start().await;
    let db = &server.app.db;
    let (checking, _) = with_a_card(db).await;
    balance(db, checking, TODAY, 90_000).await;
    let now = load(db, TODAY).await.now();
    check(&now);
    // 300 of it still has to go to the card, for the bike.
    assert_eq!((now.left(), now.short()), (60_000, 110_000));
}

#[tokio::test]
async fn transfers_to_savings_elsewhere_are_savings() {
    let server = Server::start().await;
    let db = &server.app.db;
    let (checking, _) = with_a_card(db).await;
    let last = date(2026, 12, 20);
    save(db, checking, &monthly(last, -40_000, "TRANSFER TO SAVINGS")).await;
    let back = [(date(2026, 12, 21), 5_000, "XFER FROM SAVINGS")];
    save(db, checking, &back).await;
    let now = load(db, TODAY).await.now();
    check(&now);
    // Taking money back isn't income.
    assert_eq!((now.came_in(), now.total_allocated()), (200_000, 0));
    assert_eq!((now.saving(), now.saved()), (35_000, 35_000));
    // What was moved is gone, even if the plan says less.
    let choice = Choice {
        saving: Some(10_000),
        pay_down: 0,
    };
    plan::choose(db, now.start, now.currency, choice)
        .await
        .unwrap();
    assert_eq!(load(db, TODAY).await.now().saving(), 35_000);
}

#[tokio::test]
async fn the_form_changes_the_plan() {
    let server = Server::start().await;
    let mut jon = server.ready().await;
    let db = &server.app.db;
    let today = jiff::ZonedDateTime::now().date();
    let checking = account(db, "Checking", Kind::Checking).await;
    let card = account(db, "Visa", Kind::CreditCard).await;
    let last = today.saturating_sub(10.days());
    save(db, checking, &monthly(last, 300_000, "Paycheck")).await;
    balance(db, card, last.saturating_sub(1.day()), -80_000).await;
    for (saving, pay_down) in [("lots", "5"), ("5", "-5")] {
        let fields = [("saving", saving), ("pay_down", pay_down)];
        let page = jon.submit("/plan", "/plan", &fields).await;
        assert_eq!(page.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(page.body.contains("Enter an amount, such as 200."));
    }
    let fields = [("saving", "$250"), ("pay_down", "300.50")];
    let saved = jon.submit("/plan", "/plan", &fields).await;
    assert_eq!(saved.location(), "/plan");
    let page = jon.get("/plan").await.body;
    assert!(page.contains("$2,449.50") && page.contains("Pay $300.50 to your cards"));
    assert!(jon.get("/").await.body.contains("$2,449.50"));
    // Empty goes back to what transfers and goals come to.
    let fields = [("saving", ""), ("pay_down", "")];
    jon.submit("/plan", "/plan", &fields).await.location();
    let now = load(db, today).await.now();
    assert_eq!((now.choice, now.left()), (Choice::default(), 300_000));
}
