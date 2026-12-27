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
    budget::{self, Books, Budget, Part, Plan, Sums},
    categories, demo,
    goals::{self, Details, Status},
    import::{self, Incoming, Source, Statement},
    money::{Currency, Money},
    recurring,
};

const TODAY: Date = date(2026, 12, 26);
const DECEMBER: Date = date(2026, 12, 1);
const JANUARY: Date = date(2027, 1, 1);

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

/// Saves transactions: the day, cents, and the payee.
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

async fn category(db: &SqlitePool, look: &str) -> i64 {
    let all = categories::all(db).await.unwrap();
    all.iter().find(|c| c.look == look).unwrap().id
}

async fn month(db: &SqlitePool, month: Date) -> Budget {
    Books::load(db, TODAY).await.unwrap().month(month)
}

fn sums(planned: i64, spent: i64) -> Sums {
    Sums { planned, spent }
}

fn plan(month: Date, number: i64, categories: &[(i64, Part, i64)]) -> Plan {
    let categories = categories.iter();
    Plan {
        month,
        number: Money::usd(number),
        categories: categories.map(|c| (c.0, c.1, Money::usd(c.2))).collect(),
    }
}

#[tokio::test]
async fn bills_are_fixed_and_the_rest_is_one_number() {
    let server = Server::start().await;
    let db = &server.app.db;
    demo::fill(db, TODAY).await.unwrap();
    budget::save(db, &plan(DECEMBER, 90_000, &[]))
        .await
        .unwrap();
    let december = month(db, DECEMBER).await;
    let names: Vec<&str> = december.fixed.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names.len(), 12, "{names:?}");
    let line = |name| december.fixed.iter().find(|l| l.name == name).unwrap();
    // It cost more than expected.
    assert_eq!(line("StreamBox").sums, sums(1_599, 1_799));
    // One is still to come this month.
    assert_eq!(line("Internet").sums, sums(8_000, 0));
    assert_eq!(line("Internet").due, Some(date(2026, 12, 29)));
    let news = line("News Daily");
    assert_eq!(news.sums, sums(5 * 400, 4 * 400));
    let flex = december.sums(Part::Flexible);
    assert_eq!(flex.planned, 90_000);
    let total = december.total();
    let parts = Part::ALL.map(|p| december.sums(p).spent);
    assert_eq!(total.spent, parts.iter().sum::<i64>());
    assert_eq!(december.days_left(TODAY), Some(6));

    // All of the month's spending is in the budget, and transfers aren't.
    let spent: i64 = sqlx::query_scalar(
        "SELECT -SUM(t.amount) FROM transactions t JOIN accounts a ON a.id = account_id
         LEFT JOIN categories c ON c.id = category_id
         WHERE day >= '2026-12-01' AND is_transfer = 0 AND a.kind <> 'mortgage'
             AND c.kind IS NOT 'income'",
    )
    .fetch_one(db)
    .await
    .unwrap();
    assert_eq!(total.spent, spent);

    // Next month's bills are known already.
    let january = month(db, JANUARY).await;
    assert_eq!(january.sums(Part::Fixed).spent, 0);
    let planned = january.sums(Part::Fixed).planned;
    let bills = recurring::load(db).await.unwrap();
    let monthly: i64 = bills
        .iter()
        .filter(|i| i.is_active() && i.name != "News Daily")
        .map(|i| i.cents())
        .sum();
    // Four Wednesdays.
    assert_eq!(planned, monthly + 4 * 400);
    assert_eq!(january.number, Some(90_000));
}

#[tokio::test]
async fn unspent_money_for_occasional_costs_carries_over() {
    let server = Server::start().await;
    let db = &server.app.db;
    let card = account(db, "Card", Kind::CreditCard).await;
    let travel = category(db, "travel").await;
    categories::add_rule(db, "LODGE", travel).await.unwrap();
    let (october, november) = (date(2026, 10, 1), date(2026, 11, 1));
    save(
        db,
        card,
        &[
            // Before there was a plan.
            (date(2026, 9, 5), -99_900, "PINE LODGE"),
            (date(2026, 11, 5), -4_000, "PINE LODGE"),
            (date(2026, 12, 5), -50_000, "ELM LODGE"),
            // Money back lowers spending.
            (date(2026, 12, 9), 10_000, "ELM LODGE"),
        ],
    )
    .await;
    let part = Part::Occasional;
    let set = |month, cents| plan(month, 0, &[(travel, part, cents)]);
    budget::save(db, &set(october, 15_000)).await.unwrap();
    budget::save(db, &set(DECEMBER, 20_000)).await.unwrap();
    let line = |b: Budget| {
        let mut all = b.occasional.into_iter();
        let line = all.find(|l| l.category.id == travel).unwrap();
        (line.monthly, line.carried, line.spent)
    };
    assert_eq!(line(month(db, october).await), (15_000, 0, 0));
    assert_eq!(line(month(db, november).await), (15_000, 15_000, 4_000));
    let december = month(db, DECEMBER).await;
    assert_eq!(december.sums(part), sums(46_000, 40_000));
    assert_eq!(line(december), (20_000, 26_000, 40_000));
    assert_eq!(line(month(db, JANUARY).await), (20_000, 6_000, 0));

    // As a flexible category it starts over.
    let flexible = plan(DECEMBER, 0, &[(travel, Part::Flexible, 0)]);
    budget::save(db, &flexible).await.unwrap();
    let december = month(db, DECEMBER).await;
    assert_eq!(december.sums(Part::Flexible).spent, 40_000);
    budget::save(db, &set(DECEMBER, 100)).await.unwrap();
    assert_eq!(line(month(db, DECEMBER).await), (100, 0, 40_000));
}

#[tokio::test]
async fn a_new_number_leaves_earlier_months_alone() {
    let server = Server::start().await;
    let db = &server.app.db;
    let november = date(2026, 11, 1);
    for (from, number) in [(november, 80_000), (JANUARY, 95_000), (DECEMBER, 90_000)] {
        budget::save(db, &plan(from, number, &[])).await.unwrap();
    }
    let books = Books::load(db, TODAY).await.unwrap();
    assert_eq!(books.number(date(2026, 10, 1)), None);
    assert_eq!(books.number(november), Some(80_000));
    assert_eq!(books.number(DECEMBER), Some(90_000));
    // The latest decision holds from its month on.
    assert_eq!(books.number(JANUARY), Some(90_000));
}

#[tokio::test]
async fn usual_amounts_come_from_full_months() {
    let server = Server::start().await;
    let db = &server.app.db;
    let checking = account(db, "Checking", Kind::Checking).await;
    let books = Books::load(db, TODAY).await.unwrap();
    assert_eq!((books.usual_flexible(), books.usual_income()), (None, None));
    save(
        db,
        checking,
        &[
            (date(2026, 9, 20), -70_000, "A SOFA"),
            (date(2026, 10, 4), -10_000, "B BOOKS"),
            (date(2026, 10, 9), 300_000, "PAY"),
            (date(2026, 11, 7), -20_000, "C SHOES"),
            (date(2026, 11, 9), 310_000, "PAY"),
            (date(2026, 12, 7), -90_000, "D SKIS"),
        ],
    )
    .await;
    let books = Books::load(db, TODAY).await.unwrap();
    assert_eq!(books.usual_flexible(), Some(Money::usd(15_000)));
    assert_eq!(books.usual_income(), Some(Money::usd(305_000)));
}

#[tokio::test]
async fn goals_follow_an_account_or_what_people_enter() {
    let server = Server::start().await;
    let db = &server.app.db;
    let savings = account(db, "Savings", Kind::Savings).await;
    let mut conn = db.acquire().await.unwrap();
    for (day, cents) in [
        (date(2026, 1, 5), 100_000),
        (date(2026, 9, 1), 500_000),
        (date(2026, 11, 20), 700_000),
        (TODAY, 800_000),
    ] {
        accounts::set_balance(&mut conn, savings, day, Money::usd(cents))
            .await
            .unwrap();
    }
    drop(conn);
    let details = |name: &str, account_id, by_day| Details {
        name: name.into(),
        target: Money::usd(1_000_000),
        by_day,
        account_id,
    };
    let fund = details("Fund", Some(savings), Some(date(2027, 3, 26)));
    let fund_id = goals::save(db, None, &fund).await.unwrap().unwrap();
    // Two goals can't count the same money.
    let twin = details("Twin", Some(savings), None);
    assert_eq!(goals::save(db, None, &twin).await.unwrap(), None);
    assert_eq!(
        goals::save(db, Some(fund_id), &fund).await.unwrap(),
        Some(fund_id)
    );

    let trip = details("Trip", None, None);
    let trip_id = goals::save(db, None, &trip).await.unwrap().unwrap();
    let ago = |days: i64| TODAY.saturating_sub(days.days());
    for (days, amount) in [(60, 400_000), (20, 30_000), (1, -10_000)] {
        assert!(
            goals::add_money(db, trip_id, ago(days), amount)
                .await
                .unwrap()
        );
    }
    assert!(
        !goals::add_money(db, trip_id, TODAY, -420_001)
            .await
            .unwrap()
    );
    assert!(!goals::add_money(db, fund_id, TODAY, 5).await.unwrap());

    let all = goals::load(db, TODAY).await.unwrap();
    let (fund, trip) = (&all[0], &all[1]);
    assert_eq!((fund.saved, fund.percent()), (800_000, 80));
    // 300,000 in the 116 days since the last balance from 90 days ago.
    assert_eq!(fund.pace, Some(300_000 * 30 / 116));
    assert_eq!(fund.needed(TODAY), Some(66_667));
    assert_eq!(fund.status(TODAY), Status::OnTrack);
    assert_eq!(trip.saved, 420_000);
    assert_eq!(trip.pace, Some(10_000));
    assert_eq!(trip.status(TODAY), Status::Open);
}

#[tokio::test]
async fn the_budget_pages_work() {
    let server = Server::start().await;
    let db = &server.app.db;
    let mut jon = server.ready().await;
    let today = jiff::ZonedDateTime::now().date();
    demo::fill(db, today).await.unwrap();
    let key = today.strftime("%Y-%m").to_string();
    assert!(
        jon.get("/")
            .await
            .body
            .contains("One number for flexible spending")
    );
    let page = jon.get("/budget").await;
    assert!(page.body.contains("Little Oaks Childcare"));
    assert!(!page.body.contains("Left to spend"));

    let form = format!("/budget/plan?month={key}");
    let travel = category(db, "travel").await;
    let (part, amount) = (format!("part-{travel}"), format!("amount-{travel}"));
    for (number, travel) in [("a lot", "5"), ("-5", "5"), ("900", "x"), ("", "5")] {
        let fields = [
            ("month", key.as_str()),
            ("number", number),
            (part.as_str(), "occasional"),
            (amount.as_str(), travel),
        ];
        let page = jon.submit(&form, "/budget/plan", &fields).await;
        assert_eq!(page.status, StatusCode::UNPROCESSABLE_ENTITY, "{number}");
    }
    let mut fields = [
        ("month", key.as_str()),
        ("number", "$1,200"),
        (part.as_str(), "occasional"),
        (amount.as_str(), "150.50"),
    ];
    let page = jon.submit(&form, "/budget/plan", &fields).await;
    assert_eq!(page.location(), format!("/budget?month={key}"));
    let page = jon.get("/budget").await;
    assert!(page.body.contains("of $1,200.00"));
    assert!(page.body.contains("$150.50 a month"));
    assert!(jon.get("/").await.body.contains("of $1,200 spent"));

    // Months that are over can't be changed.
    fields[0].1 = "2020-01";
    let page = jon.submit(&form, "/budget/plan", &fields).await;
    assert_eq!(page.status, StatusCode::FORBIDDEN);
    for odd in ["1999-01", "9999-12", "x"] {
        let page = jon.get(&format!("/budget?month={odd}")).await;
        assert_eq!(page.status, StatusCode::OK, "{odd}");
    }
}

#[tokio::test]
async fn the_goal_pages_work() {
    let server = Server::start().await;
    let db = &server.app.db;
    let mut jon = server.ready().await;
    assert!(
        jon.get("/goals")
            .await
            .body
            .contains("What are you saving for?")
    );
    for (field, value, words) in [
        ("name", "", "Enter a name"),
        ("target", "0", "Enter how much"),
        ("by", "2020-01-01", "Enter a day in the future"),
        ("saved", "some", "Enter an amount"),
    ] {
        let mut fields = vec![("name", "Roof"), ("target", "5000")];
        fields.retain(|f| f.0 != field);
        fields.push((field, value));
        let page = jon.submit("/goals/new", "/goals", &fields).await;
        assert_eq!(page.status, StatusCode::UNPROCESSABLE_ENTITY, "{field}");
        assert!(page.body.contains(words), "{field}");
    }
    let fields = [
        ("name", "New <roof>"),
        ("target", "$5,000"),
        ("saved", "250"),
    ];
    let page = jon.submit("/goals/new", "/goals", &fields).await;
    let path = page.location().to_owned();
    let page = jon.get(&path).await;
    assert!(page.body.contains("New &#60;roof&#62;") && page.body.contains("$250.00"));

    let money = format!("{path}/money");
    let put = [("amount", "50"), ("way", "in")];
    jon.submit(&path, &money, &put).await.location();
    let take = [("amount", "301"), ("way", "out")];
    let page = jon.submit(&path, &money, &take).await;
    assert_eq!(page.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(page.body.contains("There isn’t that much in it."));
    let goal = goals::load(db, TODAY).await.unwrap().remove(0);
    assert_eq!(goal.saved, 30_000);

    let entry = goals::entries(db, goal.id).await.unwrap()[0].id;
    let remove = format!("{path}/money/{entry}/delete");
    jon.submit(&path, &remove, &[]).await.location();
    assert_eq!(goals::load(db, TODAY).await.unwrap()[0].saved, 25_000);
    jon.submit(&path, &format!("{path}/delete"), &[])
        .await
        .location();
    assert_eq!(jon.get(&path).await.status, StatusCode::NOT_FOUND);
}
