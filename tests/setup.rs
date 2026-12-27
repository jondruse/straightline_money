mod common;

use axum::http::StatusCode;
use common::{PASSWORD, Server, claim};
use straightline::household;

#[tokio::test]
async fn nothing_opens_before_the_first_login_exists() {
    let server = Server::start().await;
    let mut visitor = server.browser();
    for path in [
        "/",
        "/household",
        "/setup/server",
        "/setup/household",
        "/sign-in",
    ] {
        assert_eq!(visitor.get(path).await.location(), "/setup", "{path}");
    }
}

#[tokio::test]
async fn the_code_in_the_log_creates_the_first_login() {
    let server = Server::start().await;
    let mut jon = server.browser();
    let typed = server.setup_code().to_lowercase().replace('-', " ");
    let page = jon.submit("/setup", "/setup", &claim(&typed)).await;
    assert_eq!(page.location(), "/setup/server");
    let hash: String = sqlx::query_scalar("SELECT password_hash FROM users")
        .fetch_one(&server.app.db)
        .await
        .unwrap();
    assert!(hash.starts_with("$argon2id$"));
}

#[tokio::test]
async fn a_wrong_code_creates_nothing_and_keeps_what_was_typed() {
    let server = Server::start().await;
    let mut visitor = server.browser();
    for code in ["", "AAAA-AAAA"] {
        let page = visitor.submit("/setup", "/setup", &claim(code)).await;
        assert_eq!(page.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(page.body.contains("isn’t the code in the log"));
        assert!(page.body.contains(r#"value="jon""#));
        assert!(!page.body.contains(PASSWORD));
    }
    assert!(!household::has_users(&server.app.db).await.unwrap());
}

#[tokio::test]
async fn names_and_passwords_are_checked() {
    let server = Server::start().await;
    let code = server.setup_code();
    let mut visitor = server.browser();
    for (name, username, password, expected) in [
        ("", "jon", PASSWORD, "Enter a name."),
        ("Jon", "jon smith", PASSWORD, "Use only letters"),
        ("Jon", "jon", "elevenchars", "at least 12"),
    ] {
        let fields = [
            ("code", code.as_str()),
            ("name", name),
            ("username", username),
            ("password", password),
        ];
        let page = visitor.submit("/setup", "/setup", &fields).await;
        assert_eq!(page.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(page.body.contains(expected), "{expected}");
    }
    assert!(!household::has_users(&server.app.db).await.unwrap());
}

#[tokio::test]
async fn the_code_stops_working_once_the_first_login_exists() {
    let server = Server::start().await;
    let mut late = server.browser();
    let token = late.get("/setup").await.token();
    server.claimed().await;

    let code = server.setup_code();
    let mut fields = claim(&code).to_vec();
    fields[2] = ("username", "mallory");
    fields.push(("csrf", &token));
    assert_eq!(late.post("/setup", &fields).await.location(), "/sign-in");
    assert_eq!(late.get("/setup").await.location(), "/sign-in");
    let people = household::users(&server.app.db).await.unwrap();
    assert_eq!(people.len(), 1);

    let restarted = Server::start_in(server.dir).await;
    assert!(restarted.app.setup_code.is_none());
}

#[tokio::test]
async fn two_people_racing_with_the_code_get_one_login() {
    let server = Server::start().await;
    let new = |username: &str| household::NewUser {
        name: "A".into(),
        username: username.into(),
        password_hash: "x".into(),
    };
    let (a, b) = (new("a"), new("b"));
    let (a, b) = tokio::join!(
        household::create_first_user(&server.app.db, &a),
        household::create_first_user(&server.app.db, &b),
    );
    assert_eq!(a.unwrap().is_some() as u8 + b.unwrap().is_some() as u8, 1);
}

#[tokio::test]
async fn the_code_is_checked_as_it_is_typed() {
    let server = Server::start().await;
    let mut visitor = server.browser();
    let code = server.setup_code();
    for (typed, expected) in [
        (code.as_str(), "Matches"),
        ("AAAA-AAAA", "Doesn’t match"),
        ("AA", ""),
    ] {
        let page = visitor
            .submit("/setup", "/setup/check", &[("code", typed)])
            .await;
        assert_eq!(page.status, StatusCode::OK);
        assert!(page.body.contains(expected));
        assert!(!page.body.contains(&code));
        if expected.is_empty() {
            assert_eq!(page.body.trim(), "");
        }
    }
}

#[tokio::test]
async fn the_key_is_shown_until_setup_moves_on_and_never_again() {
    let server = Server::start().await;
    let key = server.key();
    let mut jon = server.claimed().await;
    // Leaving early comes back here, so nobody misses it by closing the tab.
    for path in ["/plan", "/household", "/setup/household"] {
        assert_eq!(jon.get(path).await.location(), "/setup/server");
    }
    assert!(jon.get("/setup/server").await.body.contains(&key));

    let next = jon.submit("/setup/server", "/setup/server", &[]).await;
    assert_eq!(next.location(), "/setup/household");
    assert_eq!(jon.get("/setup/server").await.location(), "/");
    for path in ["/plan", "/household", "/setup/household"] {
        let page = jon.get(path).await;
        assert_eq!(page.status, StatusCode::OK);
        assert!(!page.body.contains(&key), "{path}");
    }
}
