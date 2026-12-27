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
    loans,
    money::{Currency, Money},
    plan::{self, CardPlan, Fund, Pace, Payoff, Period, Plan, When},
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

fn fund<'a>(now: &'a Period, name: &str) -> &'a Fund {
    now.funds.iter().find(|f| f.goal.name == name).unwrap()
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
    assert_eq!((visa.paid_ahead(), now.to_pay_cards()), (27_500, 0));

    let (before, earlier, later) = plan.from(Some(date(2026, 12, 4)));
    check(&before);
    assert_eq!(
        (before.start, before.end),
        (date(2026, 12, 4), date(2026, 12, 17))
    );
    let days = (date(2026, 11, 20), date(2026, 12, 3));
    assert_eq!(
        (earlier, later),
        (Some(days), Some((pay, date(2026, 12, 31))))
    );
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
    assert_eq!(fund(&now, "Trip").planned(), share(50_000));
    assert_eq!(fund(&now, "Bike").planned(), share(75_000));
    assert_eq!(fund(&now, "Someday").planned(), 0);
    assert_eq!((now.saving(), now.saved()), (share(125_000), 0));

    // Each goal has its own amount, and it goes on until people choose again.
    let bike = fund(&now, "Bike").goal.id;
    let choose = async |amount| {
        plan::choose_goal(db, now.start, bike, amount)
            .await
            .unwrap();
        load(db, TODAY).await.now()
    };
    let now = choose(Some(10_000)).await;
    check(&now);
    assert_eq!(now.saving(), share(50_000) + 10_000);
    let pace = |now: &Period| fund(now, "Bike").pace(now.start, now.every());
    // December, January and February are three months to save 1,500 in.
    assert_eq!(pace(&now), Pace::Behind(50_000, date(2027, 2, 26)));
    // Nobody saves more than the goal needs.
    let now = choose(Some(900_000)).await;
    assert_eq!(fund(&now, "Bike").planned(), 150_000);
    assert_eq!(pace(&now), Pace::OnTrack(now.start));
    let now = choose(None).await;
    assert_eq!(fund(&now, "Bike").planned(), share(75_000));
}

#[tokio::test]
async fn money_for_a_goal_counts_once() {
    let server = Server::start().await;
    let db = &server.app.db;
    let (checking, _) = with_a_card(db).await;
    let trip = account(db, "Trip money", Kind::Savings).await;
    balance(db, trip, date(2026, 12, 17), 20_000).await;
    let goal = |name: &str, account_id| Details {
        name: name.into(),
        target: Money::usd(100_000),
        by_day: None,
        account_id,
    };
    let trip_goal = goals::save(db, None, &goal("Trip", Some(trip))).await;
    let bike = goals::save(db, None, &goal("Bike", None)).await;
    let (trip_goal, bike) = (trip_goal.unwrap().unwrap(), bike.unwrap().unwrap());
    let start = date(2026, 12, 18);
    for (id, minor) in [(trip_goal, 30_000), (bike, 10_000)] {
        plan::choose_goal(db, start, id, Some(minor)).await.unwrap();
    }
    let now = load(db, TODAY).await.now();
    check(&now);
    assert_eq!(
        (now.saving(), now.saved(), now.left()),
        (40_000, 0, 130_000)
    );

    // One transfer to an account that Straightline knows, and one to a bank that it doesn't.
    let day = date(2026, 12, 21);
    save(db, trip, &[(day, 25_000, "TRANSFER FROM CHECKING")]).await;
    let out = [
        (day, -25_000, "TRANSFER TO TRIP MONEY"),
        (day, -10_000, "XFER TO SAVINGS"),
    ];
    save(db, checking, &out).await;
    let now = load(db, TODAY).await.now();
    check(&now);
    assert_eq!(fund(&now, "Trip").moved(), 25_000);
    assert_eq!(
        (now.saving(), now.saved(), now.left()),
        (40_000, 35_000, 130_000)
    );

    // Writing the second one down says nothing new. What was there on the first day is older.
    for (day, minor) in [(date(2026, 12, 19), 5_000), (day, 10_000)] {
        assert!(goals::add_money(db, bike, day, minor).await.unwrap());
    }
    let now = load(db, TODAY).await.now();
    check(&now);
    assert_eq!((now.saving(), now.saved()), (40_000, 35_000));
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
async fn the_plan_page_is_the_first_one() {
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
    // The plan is the first page.
    let page = jon.get("/").await;
    assert_eq!(page.status, StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(page.location(), "/plan");
    let page = jon.get("/plan").await.body;
    assert!(page.contains("Everything is paid until payday") && page.contains("$2,950"));
    assert!(page.contains("Safe to spend until ") && page.contains("Previous pay period"));
    assert!(!page.contains("rel=\"next\""));
    let (now, before, _) = load(db, today).await.from(None);
    let before = before.unwrap().0;
    let earlier = jon.get(&format!("/plan?from={before}")).await.body;
    assert!(earlier.contains("Left over, "));
    assert!(earlier.contains("<small>Current pay period</small>"));
    assert!(earlier.contains(&now.start.strftime("</small>%b %-d – ").to_string()));
    for odd in ["1999-01-01", "9999-12-31", "x", ""] {
        let page = jon.get(&format!("/plan?from={odd}")).await;
        assert_eq!(page.status, StatusCode::OK, "{odd}");
    }
    // Less in checking than the number says is worth a warning.
    balance(db, checking, today, 50_000).await;
    let page = jon.get("/plan").await.body;
    assert!(page.contains("$2,450 is held back"));
    assert!(page.contains("<dt>Not in checking</dt><dd>−$2,450.00</dd>"));

    // Old links still work, and lead nowhere else.
    assert_eq!(jon.get("/budget").await.location(), "/plan");
    assert_eq!(jon.get("/overview").await.location(), "/plan");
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
    let visa = &now.cards[0];
    assert_eq!((visa.before, visa.owed), (Some(100_000), Some(130_000)));
    assert_eq!((now.to_pay_cards(), visa.most_extra()), (30_000, 100_000));

    let choose = async |day: Date, plan| {
        plan::choose_card(db, day, card, plan).await.unwrap();
    };
    let extra = |extra| CardPlan {
        extra,
        ..CardPlan::default()
    };
    choose(now.start, extra(25_000)).await;
    let now = load(db, TODAY).await.now();
    check(&now);
    assert_eq!((now.left(), now.to_pay_cards()), (145_000, 55_000));

    // Paying that much changes nothing about what's safe to spend.
    let out = [(date(2026, 12, 22), -55_000, "VISA PAYMENT")];
    save(db, checking, &out).await;
    let paid = [(date(2026, 12, 23), 55_000, "PAYMENT THANK YOU")];
    save(db, card, &paid).await;
    let now = load(db, TODAY).await.now();
    check(&now);
    assert_eq!((now.left(), now.to_pay_cards()), (145_000, 0));
    let visa = &now.cards[0];
    assert_eq!(visa.owed, Some(75_000));

    // The choice goes on, but nobody pays down more than they owe.
    choose(now.start, extra(500_000)).await;
    assert_eq!(load(db, TODAY).await.now().pay_down(), 100_000);
    let (before, ..) = load(db, TODAY).await.from(Some(date(2026, 12, 4)));
    assert_eq!(before.cards[0].plan, CardPlan::default());
    save(db, checking, &[(date(2027, 1, 1), 200_000, "ACH PAYROLL")]).await;
    let next = load(db, date(2027, 1, 2)).await.now();
    assert_eq!((next.start, next.pay_down()), (date(2027, 1, 1), 75_000));
}

#[tokio::test]
async fn a_minimum_counts_when_it_is_due_before_payday() {
    let server = Server::start().await;
    let db = &server.app.db;
    let (_, card) = with_a_card(db).await;
    // This plan goes from December 18 to 31.
    let start = date(2026, 12, 18);
    let load_with = async |due_day, extra| {
        let plan = CardPlan {
            extra,
            minimum: Some(4_000),
            due_day,
            rate: Some(2_499),
        };
        plan::choose_card(db, start, card, plan).await.unwrap();
        let now = load(db, TODAY).await.now();
        check(&now);
        now
    };
    for (due_day, due, minimum) in [
        (28, date(2026, 12, 28), 4_000),
        // The 31st is the last day before payday, and the 1st is payday.
        (31, date(2026, 12, 31), 4_000),
        (1, date(2027, 1, 1), 0),
        // It was due since the plan started, so this plan paid it.
        (18, start, 4_000),
        (17, date(2027, 1, 17), 0),
    ] {
        let now = load_with(Some(due_day), 1_000).await;
        let visa = &now.cards[0];
        assert_eq!((visa.due, visa.minimum()), (Some(due), minimum));
        // The bike is new spending. It's in the total to send, but it doesn't count again.
        assert_eq!(now.to_pay_cards(), 30_000 + minimum + 1_000);
        assert_eq!(now.left(), 170_000 - minimum - 1_000);
    }
    let now = load_with(None, 0).await;
    assert_eq!((now.pay_down(), now.cards[0].due), (0, None));
    assert_eq!(now.cards[0].payoff(start, 14), None);

    // The minimum and the rest never come to more than what was owed before.
    let now = load_with(Some(28), 500_000).await;
    assert_eq!((now.pay_down(), now.cards[0].extra()), (100_000, 96_000));
    assert_eq!(now.cards[0].payoff(start, 14), Some(Payoff::Now));
    let now = load_with(Some(28), 46_000).await;
    let done = now.cards[0].payoff(start, 14);
    assert_eq!(done, Some(Payoff::Around(date(2027, 1, 15))));
    let now = load_with(Some(28), 0).await;
    let done = now.cards[0].payoff(start, 14);
    // By hand: 35 payments of 40, the first before any interest, so the last is on October 28.
    assert_eq!(done, Some(Payoff::Around(date(2029, 10, 19))));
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
    plan::choose_saving(db, now.start, now.currency, Some(10_000))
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
    let card_path = format!("/plan/card/{card}");
    for path in ["/plan/saving", &card_path] {
        for odd in ["lots", "-5"] {
            let page = jon.submit("/plan", path, &[("amount", odd)]).await;
            assert_eq!(page.status, StatusCode::UNPROCESSABLE_ENTITY);
            assert!(page.body.contains("Enter an amount, such as 200."));
            assert!(page.body.contains(&format!("value=\"{odd}\"")));
        }
    }
    let saved = jon.submit("/plan", "/plan/saving", &[("amount", "$250")]);
    assert_eq!(saved.await.location(), "/plan#saving");
    let saved = jon.submit("/plan", &card_path, &[("amount", "300.50")]);
    assert_eq!(saved.await.location(), format!("/plan#card-{card}"));
    let page = jon.get("/plan").await.body;
    assert!(page.contains(&format!(
        ">{}</span>",
        straightline::ui::whole(Money::usd(244_950))
    )));
    assert!(page.contains("<b>$300.50</b>"));
    assert!(page.contains("Add minimum") && page.contains("Add rate"));
    assert!(page.contains("<dt>Safe to spend</dt><dd>$2,449.50</dd>"));
    // The buttons work without scripts, and stop at nothing and at what is owed.
    for (amount, step, after) in [
        ("300.50", "more", 32_550),
        ("10", "less", 0),
        ("790", "more", 80_000),
        ("", "", 0),
    ] {
        let fields = [("amount", amount), ("step", step)];
        jon.submit("/plan", &card_path, &fields).await.location();
        assert_eq!(load(db, today).await.now().pay_down(), after);
    }

    // The details of a card.
    let details = format!("{card_path}/details");
    let edit = jon.get(&format!("/plan?edit={card}")).await.body;
    assert!(edit.contains(&details) && !page.contains(&details));
    for (minimum, due_day, rate, words) in [
        ("x", "2", "24.99", "Enter an amount, such as 40."),
        ("40", "32", "24.99", "Enter a day from 1 to 31."),
        ("40", "0", "24.99", "Enter a day from 1 to 31."),
        ("40", "2", "24.999", "Enter a rate, such as 24.99."),
        ("40", "2", "100", "Enter a rate, such as 24.99."),
    ] {
        let fields = [("minimum", minimum), ("due_day", due_day), ("rate", rate)];
        let page = jon.submit("/plan", &details, &fields).await;
        assert_eq!(page.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(page.body.contains(words), "{words}");
    }
    let due_day = today.day().to_string();
    let fields = [
        ("minimum", "$40"),
        ("due_day", &due_day),
        ("rate", "24.99%"),
    ];
    jon.submit("/plan", &details, &fields).await.location();
    let page = jon.get("/plan").await.body;
    assert!(page.contains("24.99%") && page.contains("Send by "));
    let now = load(db, today).await.now();
    assert_eq!((now.pay_down(), now.cards[0].extra()), (4_000, 0));
    // An amount for the card keeps its details.
    jon.submit("/plan", &card_path, &[("amount", "5")]).await;
    let plan = load(db, today).await.now().cards[0].plan;
    assert_eq!(
        (plan.extra, plan.minimum, plan.rate),
        (500, Some(4_000), Some(2_499))
    );

    // Empty goes back to what transfers come to.
    jon.submit("/plan", "/plan/saving", &[("amount", "")]).await;
    let now = load(db, today).await.now();
    assert_eq!((now.chosen_saving, now.saving()), (None, 0));

    // A goal has its own amount.
    let goal = Details {
        name: "Bike".into(),
        target: Money::usd(100_000),
        by_day: None,
        account_id: None,
    };
    let goal = goals::save(db, None, &goal).await.unwrap().unwrap();
    let path = format!("/plan/goal/{goal}");
    let page = jon.submit("/plan", &path, &[("amount", "lots")]).await;
    assert_eq!(page.status, StatusCode::UNPROCESSABLE_ENTITY);
    let fields = [("amount", "75"), ("step", "more")];
    let saved = jon.submit("/plan", &path, &fields).await;
    assert_eq!(saved.location(), format!("/plan#goal-{goal}"));
    let page = jon.get("/plan").await.body;
    assert!(page.contains("$0 of $1,000") && page.contains("value=\"100\""));
    for path in ["/plan/goal/999", "/plan/card/999", "/plan/card/999/details"] {
        let page = jon.submit("/plan", path, &[("amount", "5")]).await;
        assert_eq!(page.status, StatusCode::NOT_FOUND, "{path}");
    }
}

/// Pay on December 18, a mortgage payment on the 20th, and a loan that knows about it or not.
async fn with_a_loan(db: &SqlitePool, kind: Kind, name: &str, is_synced: bool) -> (i64, i64) {
    let (checking, _) = with_a_card(db).await;
    let loan = account(db, name, kind).await;
    let last = date(2026, 12, 20);
    save(db, checking, &monthly(last, -40_000, "LAKESHORE CU 0042")).await;
    balance(db, loan, date(2026, 12, 17), -1_000_000).await;
    if is_synced {
        save(db, loan, &monthly(last, 40_000, "RECEIVED")).await;
    }
    (checking, loan)
}

#[tokio::test]
async fn a_loan_payment_counts_with_its_loan() {
    let server = Server::start().await;
    let db = &server.app.db;
    let (checking, loan) = with_a_loan(db, Kind::Loan, "Car", true).await;
    let now = load(db, TODAY).await.now();
    check(&now);
    // The same amounts on the same days say which loan it is.
    assert_eq!(find(&now, "LAKESHORE"), []);
    let car = &now.loans[0];
    assert_eq!((car.id, car.cost(), car.to_send()), (loan, 40_000, 0));
    assert_eq!((now.total_allocated(), now.pay_down()), (0, 40_000));
    assert_eq!((now.total_spent(), now.left()), (30_000, 130_000));
    assert_eq!(now.debt_words(), "1 card and 1 loan");
    // On the day before, it's still to come. The next plan has nothing due yet.
    let before = load(db, date(2026, 12, 19)).await.now();
    assert_eq!(before.loans[0].cost(), 40_000);

    // The additional payment comes on top, and paying it changes nothing.
    let plan = CardPlan {
        extra: 10_000,
        rate: Some(600),
        ..CardPlan::default()
    };
    plan::choose_card(db, now.start, loan, plan).await.unwrap();
    let now = load(db, TODAY).await.now();
    check(&now);
    assert_eq!((now.loans[0].to_send(), now.left()), (10_000, 120_000));
    let extra = (date(2026, 12, 22), 10_000);
    save(db, checking, &[(extra.0, -extra.1, "CAR LOAN XFER")]).await;
    save(db, loan, &[(extra.0, extra.1, "PRINCIPAL")]).await;
    let now = load(db, TODAY).await.now();
    check(&now);
    assert_eq!((now.loans[0].to_send(), now.left()), (0, 120_000));
    assert_eq!(now.total_spent(), 30_000);

    // 9,500 at 6%, with 400 a month and 100 every two weeks, takes a bit over 16 months.
    let done = now.loans[0].payoff(TODAY, now.every());
    let Some(Payoff::Around(done)) = done else {
        panic!("{done:?}");
    };
    assert_eq!(done, date(2028, 5, 26));

    // Without the loan, it's a bill like any other.
    accounts::change(db, loan, Kind::Loan, false).await.unwrap();
    let now = load(db, TODAY).await.now();
    check(&now);
    assert_eq!((now.total_allocated(), now.pay_down()), (40_000, 0));
}

#[tokio::test]
async fn people_choose_what_pays_a_loan() {
    let server = Server::start().await;
    let db = &server.app.db;
    let (checking, loan) = with_a_loan(db, Kind::Mortgage, "Our home", false).await;
    let now = load(db, TODAY).await.now();
    assert_eq!((now.total_allocated(), now.loans[0].cost()), (40_000, 0));
    let item = now.allocated[0].item.unwrap();
    assert!(loans::choose_payment(db, loan, Some(item)).await.unwrap());
    let now = load(db, TODAY).await.now();
    check(&now);
    assert_eq!((now.total_allocated(), now.loans[0].cost()), (0, 40_000));
    // It stays that way after an import, and goes back if a person says so.
    save(db, checking, &[(TODAY, -100, "GUM")]).await;
    assert_eq!(load(db, TODAY).await.now().loans[0].cost(), 40_000);
    assert!(loans::choose_payment(db, loan, None).await.unwrap());
    let now = load(db, TODAY).await.now();
    assert_eq!((now.total_allocated(), now.loans[0].cost()), (40_000, 0));
    assert!(
        !loans::choose_payment(db, checking, Some(item))
            .await
            .unwrap()
    );

    // One payment by itself. A payment that people typed is the same money.
    let plan = CardPlan {
        minimum: Some(5_000),
        due_day: Some(28),
        ..CardPlan::default()
    };
    plan::choose_card(db, now.start, loan, plan).await.unwrap();
    let left = load(db, TODAY).await.now().left();
    let once = [(date(2026, 12, 24), -5_000, "CHECK 118")];
    save(db, checking, &once).await;
    let now = load(db, TODAY).await.now();
    assert_eq!(now.left(), left - 5_000);
    let id = sqlx::query_scalar("SELECT id FROM transactions WHERE description = 'CHECK 118'");
    let id: i64 = id.fetch_one(db).await.unwrap();
    assert!(loans::choose_loan(db, id, Some(loan)).await.unwrap());
    assert!(!loans::choose_loan(db, id, Some(checking)).await.unwrap());
    let now = load(db, TODAY).await.now();
    check(&now);
    assert_eq!((now.left(), now.loans[0].to_send()), (left, 0));
}

#[tokio::test]
async fn borrowing_from_a_credit_line_is_not_income() {
    let server = Server::start().await;
    let db = &server.app.db;
    let (checking, line) = with_a_loan(db, Kind::CreditLine, "HELOC", true).await;
    let left = load(db, TODAY).await.now().left();
    let day = date(2026, 12, 23);
    save(
        db,
        line,
        &[
            (day, -50_000, "ADVANCE"),
            (day, -7_000, "ROOF REPAIR"),
            (day, -4_000, "INTEREST CHARGE"),
        ],
    )
    .await;
    save(db, checking, &[(day, 50_000, "ONLINE TRANSFER")]).await;
    let now = load(db, TODAY).await.now();
    check(&now);
    assert_eq!(now.came_in(), 200_000);
    let line = &now.loans[0];
    assert_eq!((line.borrowed, line.drawn), (57_000, 50_000));
    // What was moved can be spent, like money that comes back from savings. The roof is only
    // in the balance.
    assert_eq!((now.saving(), now.left()), (0, left + 50_000));
}

#[tokio::test]
async fn a_loan_and_its_property_are_filled_in_on_the_plan() {
    let server = Server::start().await;
    let mut jon = server.ready().await;
    let db = &server.app.db;
    let today = jiff::ZonedDateTime::now().date();
    let checking = account(db, "Checking", Kind::Checking).await;
    let last = today.saturating_sub(10.days());
    save(db, checking, &monthly(last, 500_000, "Paycheck")).await;
    let paid = today.saturating_sub(5.days());
    save(db, checking, &monthly(paid, -200_000, "BIG BANK")).await;
    let fields = [
        ("name", "Mortgage"),
        ("kind", "mortgage"),
        ("balance", "250000"),
    ];
    let added = jon.submit("/accounts/new?kind=loan", "/accounts/new", &fields);
    let to = added.await.location().to_owned();
    assert_eq!(to, "/plan?edit=2#card-2-part");
    let page = jon.get("/plan?edit=2").await.body;
    for words in [
        "Credit Cards &amp; Loans",
        "Big Bank, $2,000.00 a month",
        "Add property value",
        "Choose payment",
    ] {
        assert!(page.contains(words), "{words}");
    }
    let item = load(db, today).await.now().allocated[0].item.unwrap();
    let item = item.to_string();
    let path = "/plan/card/2/details";
    let send = |payment: &str, rate: &str, property: &str, value: &str| {
        [
            ("payment", payment.to_owned()),
            ("minimum", String::new()),
            ("due_day", String::new()),
            ("rate", rate.to_owned()),
            ("property", property.to_owned()),
            ("value", value.to_owned()),
        ]
    };
    macro_rules! submit {
        ($fields:expr) => {{
            let fields = $fields;
            let fields: Vec<(&str, &str)> = fields.iter().map(|(n, v)| (*n, v.as_str())).collect();
            jon.submit("/plan", path, &fields).await
        }};
    }
    let odd = submit!(send(&item, "6", "", "lots"));
    assert_eq!(odd.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(odd.body.contains("Enter an amount, such as 390,000."));
    let saved = submit!(send(&item, "6", "", "390,000"));
    assert_eq!(saved.location(), "/plan#card-2-part");
    let now = load(db, today).await.now();
    let home = now.loans[0].property.as_ref().unwrap();
    assert_eq!(
        (home.value, home.owned()),
        (Some(39_000_000), Some(14_000_000))
    );
    assert_eq!((now.total_allocated(), now.pay_down()), (0, 200_000));
    let page = jon.get("/plan").await.body;
    for words in ["$390,000", "Yours after the loan", "$140,000", "6.00%"] {
        assert!(page.contains(words), "{words}");
    }
    let worth = jon.get("/accounts").await.body;
    assert!(worth.contains("By hand, $140,000 of it is yours"));

    // The same house again changes its value, and never adds a second one.
    let home = home.id.to_string();
    submit!(send(&item, "6", &home, "400000")).location();
    let odd = submit!(send(&item, "6", "", "410000"));
    assert!(odd.body.contains("Choose the property that is worth this."));
    submit!(send(&item, "6", "", "400000")).location();
    let all = accounts::list(db).await.unwrap();
    assert_eq!(all.len(), 3);
    assert!(load(db, today).await.now().loans[0].property.is_none());
    submit!(send(&item, "6", &home, "")).location();
    let now = load(db, today).await.now();
    let home = now.loans[0].property.as_ref().unwrap();
    assert_eq!(home.value, Some(40_000_000));
    // The page of a payment says where it goes.
    let page = jon.get(&format!("/recurring/{item}")).await.body;
    assert!(page.contains("Pays off"));
}
