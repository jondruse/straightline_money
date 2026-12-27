//! The settings pages, and changing your own login.

mod common;

use axum::http::StatusCode;
use common::{PASSWORD, Server};

const NEW: &str = "another made-up one";

#[tokio::test]
async fn a_password_change_needs_the_old_one_and_signs_out_the_rest() {
    let server = Server::start().await;
    let mut jon = server.ready().await;
    let mut phone = server.browser();
    let login = [("username", "jon"), ("password", PASSWORD)];
    phone
        .submit("/sign-in", "/sign-in", &login)
        .await
        .location();
    let page = jon.get("/settings/you").await;
    assert!(page.body.contains("In this browser and 1 other."));

    let change = "/settings/password";
    for (current, new) in [("wrong password", NEW), (PASSWORD, "short")] {
        let fields = [("current", current), ("password", new)];
        let page = jon.submit("/settings/you", change, &fields).await;
        assert_eq!(page.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(!page.body.contains(current) && !page.body.contains(NEW));
    }
    assert_eq!(phone.get("/more").await.status, StatusCode::OK);

    let before = jon.cookies.clone();
    let fields = [("current", PASSWORD), ("password", NEW)];
    let done = jon.submit("/settings/you", change, &fields).await;
    assert_eq!(done.location(), "/settings/you?done=password");
    assert_ne!(jon.cookies, before);
    assert_eq!(jon.get("/more").await.status, StatusCode::OK);
    assert_eq!(phone.get("/more").await.location(), "/sign-in");
    let mut stolen = jon.clone();
    stolen.cookies = before;
    assert_eq!(stolen.get("/more").await.location(), "/sign-in");

    let page = phone.submit("/sign-in", "/sign-in", &login).await;
    assert_eq!(page.status, StatusCode::UNPROCESSABLE_ENTITY);
    let login = [("username", "jon"), ("password", NEW)];
    phone
        .submit("/sign-in", "/sign-in", &login)
        .await
        .location();
    jon.submit("/settings/you", "/settings/sign-out-others", &[])
        .await
        .location();
    assert_eq!(phone.get("/more").await.location(), "/sign-in");
    assert_eq!(jon.get("/more").await.status, StatusCode::OK);
}

#[tokio::test]
async fn guessing_the_old_password_is_slowed_down() {
    let server = Server::start().await;
    let mut jon = server.ready().await;
    let wrong = [("current", "wrong password"), ("password", NEW)];
    for _ in 0..5 {
        jon.submit("/settings/you", "/settings/password", &wrong)
            .await;
    }
    let right = [("current", PASSWORD), ("password", NEW)];
    let page = jon
        .submit("/settings/you", "/settings/password", &right)
        .await;
    assert_eq!(page.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(page.body.contains("Too many wrong passwords."));
}

#[tokio::test]
async fn names_can_change_but_not_to_someone_elses() {
    let server = Server::start().await;
    let mut jon = server.ready().await;
    sqlx::query(
        "INSERT INTO users (name, username, password_hash, created_at) VALUES ('Sam', 'sam', '', 0)",
    )
    .execute(&server.app.db)
    .await
    .unwrap();
    for (name, username) in [("Jon", "SAM"), ("", "jon"), ("Jon", "two words")] {
        let fields = [("name", name), ("username", username)];
        let page = jon.submit("/settings/you", "/settings/you", &fields).await;
        assert_eq!(page.status, StatusCode::UNPROCESSABLE_ENTITY, "{username}");
    }
    let fields = [("name", "Jonathan"), ("username", "jonathan")];
    let done = jon.submit("/settings/you", "/settings/you", &fields).await;
    assert_eq!(done.location(), "/settings/you?done=saved");
    assert!(jon.get("/settings").await.body.contains("Jonathan and Sam"));
    let login = [("username", "jonathan"), ("password", PASSWORD)];
    let mut phone = server.browser();
    phone
        .submit("/sign-in", "/sign-in", &login)
        .await
        .location();
}

#[tokio::test]
async fn backups_can_be_made_and_the_key_stays_hidden() {
    let server = Server::start().await;
    let mut jon = server.ready().await;
    assert!(jon.get("/settings/server").await.body.contains("None yet."));
    let done = jon
        .submit("/settings/server", "/settings/backup", &[])
        .await;
    let page = jon.get(done.location()).await;
    assert!(page.body.contains("Backed up.") && page.body.contains("straightline-v"));
    assert_eq!(
        straightline::db::backups(&server.app.config).unwrap().len(),
        1
    );
    assert!(!page.body.contains(&server.key()));
}
