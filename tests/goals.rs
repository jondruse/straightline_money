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
    goals::{self, Details, Status},
    money::{Currency, Money},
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
