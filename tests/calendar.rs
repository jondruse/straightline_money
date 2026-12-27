mod common;

use axum::http::StatusCode;
use common::Server;
use jiff::{ToSpan, civil::date};
use straightline::{
    demo, feed,
    forecast::{self, Reason},
    recurring,
};

fn hidden_in(page: &str, start: &str, end: &str) -> String {
    let rest = page.split_once(start).expect(start).1;
    rest.split_once(end).unwrap().0.to_owned()
}

#[tokio::test]
async fn the_forecast_counts_bills_pay_and_card_payments() {
    let server = Server::start().await;
    let db = &server.app.db;
    let today = date(2026, 12, 26);
    let end = date(2027, 1, 26);
    demo::fill(db, today).await.unwrap();
    let items = recurring::load(db).await.unwrap();
    let all = forecast::load(db, &items, today, end).await.unwrap();
    let names: Vec<&str> = all.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(
        names,
        ["Everyday Checking", "Emergency Savings", "Joint Savings"]
    );
    let checking = &all[0];
    assert_eq!((checking.known, checking.opening), (today, 648_022));
    let days = |name: &str| -> Vec<_> {
        let mine = checking.moves.iter().filter(|m| m.name == name);
        mine.map(|m| (m.day, m.minor)).collect()
    };
    // Paid on the 22nd, every two weeks.
    let pay = [(date(2027, 1, 5), 420_000), (date(2027, 1, 19), 420_000)];
    assert_eq!(days("Paycheck"), pay);
    assert_eq!(days("Home Loan Payment"), [(date(2027, 1, 1), -215_000)]);
    assert_eq!(days("Cash Back Card Payment").len(), 1);
    assert_eq!(days("Transfer to Joint Savings").len(), 2);
    // The card pays for this one, so it's in the card payment.
    assert!(days("StreamBox").is_empty());
    // The same move reaches the other account.
    assert!(all[2].moves.iter().all(|m| m.reason == Reason::Transfer));
    assert_eq!(all[2].moves.iter().map(|m| m.minor).sum::<i64>(), 60_000);

    let balances = checking.days(today, end);
    assert_eq!(balances.len(), 32);
    assert_eq!(balances[0], (today, 648_022));
    let moved: i64 = checking.moves.iter().map(|m| m.minor).sum();
    let everyday = checking.a_day().unwrap().minor;
    assert!((1_000..10_000).contains(&everyday), "{everyday}");
    let last = balances[31].1;
    assert!((last - (648_022 + moved - 31 * everyday)).abs() < 31);
}

#[tokio::test]
async fn an_old_balance_is_brought_up_to_date() {
    let server = Server::start().await;
    let db = &server.app.db;
    demo::fill(db, date(2026, 12, 26)).await.unwrap();
    // Two weeks without news.
    let today = date(2027, 1, 9);
    let items = recurring::load(db).await.unwrap();
    let all = forecast::load(db, &items, today, today.saturating_add(1.month()))
        .await
        .unwrap();
    let checking = &all[0];
    assert_eq!(checking.known, date(2026, 12, 26));
    let expected: i64 = checking
        .moves
        .iter()
        .filter(|m| m.day <= today)
        .map(|m| m.minor)
        .sum();
    assert!(expected != 0);
    let now = checking.days(today, today)[0].1;
    let everyday = checking.a_day().unwrap().minor;
    assert!((now - (648_022 + expected - 14 * everyday)).abs() < 14);
}

#[tokio::test]
async fn shows_the_calendar_and_the_week_ahead() {
    let server = Server::start().await;
    let mut jon = server.ready().await;
    let empty = jon.get("/calendar").await;
    assert_eq!(empty.status, StatusCode::OK);
    assert!(empty.body.contains("No forecast yet"));

    let today = jiff::ZonedDateTime::now().date();
    demo::fill(&server.app.db, today).await.unwrap();
    let page = jon.get("/calendar?ahead=3").await;
    assert!(page.body.contains("Everyday Checking at its lowest"));
    assert!(page.body.contains("data-points="));
    let home = jon.get("/").await.body;
    assert!(home.contains("Next 7 days") && home.contains("Internet"));
    assert!(home.contains("covers it, with") || home.contains("short on"));
    let next = today.first_of_month().saturating_add(1.month());
    let page = jon
        .get(&format!("/calendar?month={}", next.strftime("%Y-%m")))
        .await;
    assert!(page.body.contains("Home Loan Payment") && page.body.contains("+$4,200.00"));
    for odd in ["9999-12", "0001-01", "x", ""] {
        let path = format!("/calendar?month={odd}&account=99999999999999999999&ahead=-5");
        assert_eq!(jon.get(&path).await.status, StatusCode::OK, "{odd}");
    }
}

#[tokio::test]
async fn a_calendar_app_reads_the_feed_with_only_its_link() {
    let server = Server::start().await;
    let mut jon = server.ready().await;
    let today = jiff::ZonedDateTime::now().date();
    demo::fill(&server.app.db, today).await.unwrap();
    assert!(!jon.get("/calendar").await.body.contains("/feeds/"));
    let page = jon.submit("/calendar", "/calendar/link", &[]).await;
    assert_eq!(page.location(), "/calendar#feed");
    let body = jon.get("/calendar").await.body;
    let token = hidden_in(&body, "http://192.168.1.20:8080/feeds/", ".ics");
    assert!(token.len() >= 43);
    assert!(body.contains(&format!("webcal://192.168.1.20:8080/feeds/{token}.ics")));

    // An app without a login.
    let path = format!("/feeds/{token}.ics");
    let mut app = server.browser();
    let read = app.get(&path).await;
    assert_eq!(read.status, StatusCode::OK);
    assert_eq!(read.headers["content-type"], "text/calendar; charset=utf-8");
    assert_eq!(read.headers["cache-control"], "no-store");
    assert!(read.set_cookies().is_empty());
    let text = &read.body;
    assert!(text.starts_with("BEGIN:VCALENDAR\r\n") && text.ends_with("END:VCALENDAR\r\n"));
    assert!(
        text.split("\r\n")
            .all(|l| l.len() <= 75 && !l.contains('\n'))
    );
    let events = text.matches("BEGIN:VEVENT").count();
    assert_eq!(events, text.matches("END:VEVENT").count());
    // A year of monthly payments, and what was paid lately.
    let paid = text
        .matches("SUMMARY:Home Loan Payment\\, $2\\,150.00 paid")
        .count();
    let all = text.matches("SUMMARY:Home Loan Payment\\,").count();
    assert!(
        (1..=3).contains(&paid) && (12..=13).contains(&(all - paid)),
        "{paid} {all}"
    );
    // Income and balances stay out of it.
    assert!(!text.contains("Paycheck") && !text.contains("6\\,480"));
    let mut ids: Vec<&str> = text.lines().filter(|l| l.starts_with("UID:")).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), events);

    // It opens nothing else, and only the exact link works.
    assert_eq!(app.get("/calendar").await.location(), "/sign-in");
    for bad in ["/feeds/.ics", "/feeds/x.ics", &format!("/feeds/{token}")] {
        assert_eq!(app.get(bad).await.status, StatusCode::NOT_FOUND, "{bad}");
    }
    jon.submit("/calendar", "/calendar/link", &[]).await;
    assert_eq!(app.get(&path).await.status, StatusCode::NOT_FOUND);
    let new = feed::token(&server.app.db, 1).await.unwrap().unwrap();
    let path = format!("/feeds/{new}.ics");
    assert_eq!(app.get(&path).await.status, StatusCode::OK);
    jon.submit("/calendar", "/calendar/link/delete", &[]).await;
    assert_eq!(app.get(&path).await.status, StatusCode::NOT_FOUND);
}
