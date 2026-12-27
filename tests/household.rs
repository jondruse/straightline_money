mod common;

use axum::http::StatusCode;
use common::{Browser, PASSWORD, Server, between};
use straightline::household;

const SAM: [(&str, &str); 2] = [("username", "sam"), ("password", PASSWORD)];

/// Invites someone and returns the link's path.
async fn invite(jon: &mut Browser, name: &str) -> String {
    let page = jon
        .submit("/household", "/household/invites", &[("name", name)])
        .await;
    let page = jon.get(page.location()).await;
    let link = between(&page.body, "http://192.168.1.20:8080", "\"").expect("no link");
    link.to_owned()
}

#[tokio::test]
async fn an_invited_person_joins_with_their_own_login() {
    let server = Server::start().await;
    let mut jon = server.ready().await;
    let link = invite(&mut jon, "Sam").await;
    let mut sam = server.browser();
    let page = sam.get(&link).await;
    assert!(page.body.contains("Hi Sam, Jon added you to the household"));
    assert!(page.body.contains("Jon’s own server, at 192.168.1.20"));
    assert!(page.body.contains(r#"value="sam""#));

    assert_eq!(sam.submit(&link, &link, &SAM).await.location(), "/");
    assert!(sam.get("/plan").await.body.contains("You’re in, Sam"));
    // Both see the same household.
    for browser in [&mut jon, &mut sam] {
        let page = browser.get("/household").await;
        assert!(page.body.contains(">Jon<") && page.body.contains(">Sam<"));
        assert!(!page.body.contains("Invited"));
    }
}

#[tokio::test]
async fn a_removed_person_is_out_and_the_shared_data_stays() {
    let server = Server::start().await;
    let db = &server.app.db;
    let mut jon = server.ready().await;
    let link = invite(&mut jon, "Sam").await;
    let mut sam = server.browser();
    sam.submit(&link, &link, &SAM).await.location();
    sam.submit("/calendar", "/calendar/link", &[])
        .await
        .location();
    let feed: String = sqlx::query_scalar("SELECT token FROM calendar_feeds")
        .fetch_one(db)
        .await
        .unwrap();
    let copied = invite(&mut jon, "Alex").await;
    straightline::demo::fill(db, jiff::ZonedDateTime::now().date())
        .await
        .unwrap();
    sqlx::query("UPDATE recurring SET owner_id = 2")
        .execute(db)
        .await
        .unwrap();
    let count = "SELECT (SELECT COUNT(*) FROM recurring) + (SELECT COUNT(*) FROM transactions)";
    let before: i64 = sqlx::query_scalar(count).fetch_one(db).await.unwrap();

    // Nobody can remove themselves, so someone is always left.
    let own = jon.submit("/household", "/household/1/remove", &[]).await;
    assert_eq!(own.status, StatusCode::NOT_FOUND);
    assert_eq!(
        jon.get("/household/1/remove").await.status,
        StatusCode::NOT_FOUND
    );

    let page = "/household/2/remove";
    assert!(jon.get(page).await.body.contains("Remove Sam?"));
    assert_eq!(household::users(db).await.unwrap().len(), 2);
    assert_eq!(jon.submit(page, page, &[]).await.location(), "/household");
    assert_eq!(sam.get("/").await.location(), "/sign-in");
    let again = sam.submit("/sign-in", "/sign-in", &SAM).await;
    assert_eq!(again.status, StatusCode::UNPROCESSABLE_ENTITY);
    let feed = sam.get(&format!("/feeds/{feed}.ics")).await;
    assert_eq!(feed.status, StatusCode::NOT_FOUND);
    assert_eq!(sam.get(&copied).await.status, StatusCode::GONE);
    let after: i64 = sqlx::query_scalar(count).fetch_one(db).await.unwrap();
    assert_eq!(before, after);
    // Someone who was just removed can't remove anyone.
    assert!(!household::remove(db, 1, 2).await.unwrap());
}

#[tokio::test]
async fn an_invite_works_once() {
    let server = Server::start().await;
    let mut jon = server.ready().await;
    let link = invite(&mut jon, "Sam").await;
    let mut late = server.browser();
    let token = late.get(&link).await.token();
    server.browser().submit(&link, &link, &SAM).await;

    let fields = [
        ("username", "mallory"),
        ("password", PASSWORD),
        ("csrf", token.as_str()),
    ];
    assert_eq!(late.post(&link, &fields).await.status, StatusCode::GONE);
    assert_eq!(late.get(&link).await.status, StatusCode::GONE);
    assert_eq!(household::users(&server.app.db).await.unwrap().len(), 2);
}

#[tokio::test]
async fn expired_cancelled_and_replaced_links_stop_working() {
    let server = Server::start().await;
    let mut jon = server.ready().await;
    let mut visitor = server.browser();

    let first = invite(&mut jon, "Sam").await;
    assert_eq!(visitor.get(&first).await.status, StatusCode::OK);
    sqlx::query("UPDATE invites SET expires_at = ?")
        .bind(straightline::now())
        .execute(&server.app.db)
        .await
        .unwrap();
    assert_eq!(visitor.get(&first).await.status, StatusCode::GONE);
    let page = jon.get("/household").await;
    assert!(page.body.contains("Sam’s link has expired"));
    assert!(!page.body.contains(&first));

    let page = jon
        .submit("/household", "/household/invites/1/renew", &[])
        .await;
    let page = jon.get(page.location()).await;
    let second = between(&page.body, "http://192.168.1.20:8080", "\"").unwrap();
    assert_ne!(first, second);
    assert_eq!(visitor.get(&first).await.status, StatusCode::GONE);
    assert_eq!(visitor.get(second).await.status, StatusCode::OK);

    jon.submit("/household", "/household/invites/1/cancel", &[])
        .await;
    assert_eq!(visitor.get(second).await.status, StatusCode::GONE);
}

#[tokio::test]
async fn a_taken_username_does_not_use_up_the_invite() {
    let server = Server::start().await;
    let mut jon = server.ready().await;
    let link = invite(&mut jon, "Sam").await;
    let mut sam = server.browser();
    let taken = [("username", "JON"), ("password", PASSWORD)];
    let page = sam.submit(&link, &link, &taken).await;
    assert_eq!(page.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(page.body.contains("already has that username"));
    assert_eq!(sam.submit(&link, &link, &SAM).await.location(), "/");
}

#[tokio::test]
async fn names_are_escaped() {
    let server = Server::start().await;
    let mut jon = server.ready().await;
    let link = invite(&mut jon, "<script>alert(1)</script>").await;
    for page in [
        jon.get("/household").await,
        server.browser().get(&link).await,
    ] {
        assert!(!page.body.contains("<script>alert"));
    }
}

#[tokio::test]
async fn the_page_warns_when_a_link_only_works_on_this_computer() {
    let server = Server::start().await;
    let mut jon = server.ready().await;
    invite(&mut jon, "Sam").await;
    let page = jon.get("/household").await;
    assert!(page.body.contains("on your home network or VPN"));
    jon.headers = vec![("host".into(), "localhost:8080".into())];
    let page = jon.get("/household").await;
    assert!(page.body.contains("only works on this computer"));
}
