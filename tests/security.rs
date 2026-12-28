mod common;

use axum::http::StatusCode;
use common::{PASSWORD, Server, between};
use straightline::auth;

#[tokio::test]
async fn every_change_needs_a_form_token() {
    let server = Server::start().await;
    let mut jon = server.ready().await;
    for path in [
        "/setup",
        "/setup/check",
        "/household/2/remove",
        "/plan/saving",
        "/plan/goal/1",
        "/plan/card/1",
        "/plan/card/1/details",
        "/setup/server",
        "/sign-in",
        "/sign-out",
        "/join/ABCD-EFGH",
        "/household/invites",
        "/household/invites/1/renew",
        "/household/invites/1/cancel",
        "/a/route/that/does/not/exist",
    ] {
        for fields in [vec![], vec![("csrf", "wrong")]] {
            let page = jon.post(path, &fields).await;
            assert_eq!(page.status, StatusCode::FORBIDDEN, "{path}");
        }
    }
    assert_eq!(jon.get("/plan").await.status, StatusCode::OK);
}

#[tokio::test]
async fn a_token_from_another_browser_does_not_work() {
    let server = Server::start().await;
    let mut jon = server.ready().await;
    let other = server.browser().get("/sign-in").await.token();
    let page = jon.post("/sign-out", &[("csrf", &other)]).await;
    assert_eq!(page.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn private_pages_need_a_login() {
    let server = Server::start().await;
    server.ready().await;
    let mut visitor = server.browser();
    for path in [
        "/",
        "/household",
        "/setup/server",
        "/setup/household",
        "/import",
        "/transactions",
        "/categories",
        "/accounts",
        "/recurring",
        "/recurring/new",
        "/calendar",
        "/alerts",
        "/alerts/new",
        "/settings",
        "/settings/you",
        "/settings/server",
        "/income",
        "/net-worth",
        "/accounts/new",
        "/overview",
        "/plan",
        "/goals",
        "/goals/new",
        "/docs",
        "/docs/overview",
        "/more",
        "/connect",
    ] {
        assert_eq!(visitor.get(path).await.location(), "/sign-in", "{path}");
    }
    for path in [
        "/connect",
        "/connections/1/sync",
        "/connections/1/disconnect",
    ] {
        let page = visitor.submit("/sign-in", path, &[("token", "x")]).await;
        assert_eq!(page.location(), "/sign-in", "{path}");
    }
    let invite = [("name", "Mallory")];
    let page = visitor
        .submit("/sign-in", "/household/invites", &invite)
        .await;
    assert_eq!(page.location(), "/sign-in");
    visitor
        .cookies
        .insert("straightline_session".into(), "made-up".into());
    assert_eq!(visitor.get("/").await.location(), "/sign-in");
}

#[tokio::test]
async fn signing_in_and_out() {
    let server = Server::start().await;
    server.ready().await;
    let mut jon = server.browser();
    let fields = [("username", "JON"), ("password", PASSWORD)];
    assert_eq!(
        jon.submit("/sign-in", "/sign-in", &fields).await.location(),
        "/"
    );
    assert!(jon.get("/plan").await.body.contains("You’re in, Jon"));

    let copied = jon.clone();
    assert_eq!(
        jon.submit("/plan", "/sign-out", &[]).await.location(),
        "/sign-in"
    );
    assert_eq!(jon.get("/").await.location(), "/sign-in");
    // The session is gone from the server, not only from the browser.
    assert_eq!(copied.clone().get("/").await.location(), "/sign-in");
}

#[tokio::test]
async fn a_failed_sign_in_does_not_say_which_part_was_wrong() {
    let server = Server::start().await;
    server.ready().await;
    let mut visitor = server.browser();
    for fields in [
        [("username", "jon"), ("password", "not the password")],
        [("username", "nobody"), ("password", PASSWORD)],
    ] {
        let page = visitor.submit("/sign-in", "/sign-in", &fields).await;
        assert_eq!(page.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(page.body.contains("username and password don’t match"));
    }
}

#[tokio::test]
async fn guessing_passwords_is_slowed_down() {
    let server = Server::start().await;
    server.ready().await;
    let mut visitor = server.browser();
    let guess = [("username", "jon"), ("password", "wrong wrong wrong")];
    for _ in 0..5 {
        visitor.submit("/sign-in", "/sign-in", &guess).await;
    }
    let right = [("username", "jon"), ("password", PASSWORD)];
    let page = visitor.submit("/sign-in", "/sign-in", &right).await;
    assert!(page.body.contains("Too many wrong passwords"));
}

#[tokio::test]
async fn session_cookies_are_protected_and_stored_as_hashes() {
    let server = Server::start().await;
    server.ready().await;
    let fields = [("username", "jon"), ("password", PASSWORD)];

    let mut plain = server.browser();
    let page = plain.submit("/sign-in", "/sign-in", &fields).await;
    let cookie = page.set_cookies()[0].to_owned();
    assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Lax"));
    assert!(!cookie.contains("Secure"));

    let mut proxied = server.browser();
    proxied
        .headers
        .push(("x-forwarded-proto".into(), "https".into()));
    let page = proxied.submit("/sign-in", "/sign-in", &fields).await;
    assert!(page.set_cookies()[0].contains("; Secure"));

    let hashes: Vec<Vec<u8>> = sqlx::query_scalar("SELECT token_hash FROM sessions")
        .fetch_all(&server.app.db)
        .await
        .unwrap();
    let token = plain.cookies["straightline_session"].as_bytes();
    assert!(hashes.iter().all(|h| h.len() == 32 && h != token));
}

#[tokio::test]
async fn old_sessions_expire_and_used_ones_are_extended() {
    let server = Server::start().await;
    let mut jon = server.ready().await;
    let set = async |seconds: i64| {
        sqlx::query("UPDATE sessions SET expires_at = ?")
            .bind(straightline::now() + seconds)
            .execute(&server.app.db)
            .await
            .unwrap();
    };
    set(60).await;
    let page = jon.get("/plan").await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.set_cookies()[0].contains("Max-Age=2592000"));
    assert!(jon.get("/").await.set_cookies().is_empty());
    set(-1).await;
    assert_eq!(jon.get("/").await.location(), "/sign-in");
}

#[tokio::test]
async fn resetting_a_password_signs_out_every_browser() {
    let server = Server::start().await;
    let mut jon = server.ready().await;
    let db = &server.app.db;
    assert!(
        !auth::reset_password(db, "nobody", "a new password")
            .await
            .unwrap()
    );
    assert!(
        auth::reset_password(db, "Jon", "a new password")
            .await
            .unwrap()
    );
    assert_eq!(jon.get("/").await.location(), "/sign-in");
    let old = [("username", "jon"), ("password", PASSWORD)];
    let page = jon.submit("/sign-in", "/sign-in", &old).await;
    assert_eq!(page.status, StatusCode::UNPROCESSABLE_ENTITY);
    let new = [("username", "jon"), ("password", "a new password")];
    assert_eq!(
        jon.submit("/sign-in", "/sign-in", &new).await.location(),
        "/"
    );
}

#[tokio::test]
async fn pages_load_nothing_from_other_sites() {
    let server = Server::start().await;
    let mut jon = server.ready().await;
    let home = jon.get("/plan").await;
    let policy = home.headers["content-security-policy"].to_str().unwrap();
    assert!(policy.starts_with("default-src 'none'"));
    assert!(!policy.contains("http") && !policy.contains("unsafe"));
    assert_eq!(home.headers["cache-control"], "no-store");
    assert_eq!(home.headers["referrer-policy"], "no-referrer");

    let css = jon.get("/assets/app.css").await;
    assert_eq!(css.status, StatusCode::OK);
    assert!(!css.body.contains("//fonts") && !css.body.contains("https:"));
    for path in [
        "/household",
        "/import",
        "/transactions",
        "/categories",
        "/recurring",
        "/recurring/new",
        "/calendar",
        "/income",
        "/net-worth",
        "/accounts/new",
        "/plan",
        "/goals",
        "/goals/new",
        "/more",
        "/setup/household",
    ] {
        let body = jon.get(path).await.body;
        assert!(!body.contains(r#"src="http"#) && !body.contains(r#"href="http"#));
        assert!(
            !body.contains("style=\""),
            "the policy blocks inline styles"
        );
        for asset in body.split("\"/assets/").skip(1) {
            let asset = format!("/assets/{}", asset.split('"').next().unwrap());
            assert_eq!(jon.get(&asset).await.status, StatusCode::OK, "{asset}");
        }
    }
    let etag = css.headers["etag"].to_str().unwrap().to_owned();
    jon.headers.push(("if-none-match".into(), etag));
    let again = jon.get("/assets/app.css").await;
    assert_eq!(again.status, StatusCode::NOT_MODIFIED);
}

#[tokio::test]
async fn the_health_check_needs_no_login_and_sets_no_cookies() {
    let server = Server::start().await;
    let page = server.browser().get("/health").await;
    assert_eq!((page.status, page.body.as_str()), (StatusCode::OK, "ok"));
    assert!(page.set_cookies().is_empty());
}

#[tokio::test]
async fn the_app_can_be_installed() {
    let server = Server::start().await;
    let mut jon = server.ready().await;
    let home = jon.get("/plan").await;
    assert!(
        home.body
            .contains(r#"rel="manifest" href="/assets/app.webmanifest?v=3""#)
    );
    let policy = home.headers["content-security-policy"].to_str().unwrap();
    assert!(policy.contains("manifest-src 'self'"));
    let manifest = jon.get("/assets/app.webmanifest").await;
    let manifest: serde_json::Value = serde_json::from_str(&manifest.body).unwrap();
    for icon in manifest["icons"].as_array().unwrap() {
        let page = jon.get(icon["src"].as_str().unwrap()).await;
        assert_eq!(page.status, StatusCode::OK, "{icon}");
        // The same number everywhere, so browsers don't keep an old icon.
        let number = icon["src"].as_str().unwrap().split_once('?').unwrap().1;
        assert_eq!(home.body.matches(number).count(), 3);
    }
}

#[tokio::test]
async fn the_script_can_tell_an_answer_from_a_page() {
    let server = Server::start().await;
    let mut jon = server.ready().await;
    let page = jon.get("/categories").await;
    assert!(page.body.contains(r##"id="app" hx-boost="true""##));
    assert!(!page.headers.contains_key("x-form-answer"));
    // Every page names the same version, so that an open page notices an update.
    let build = between(&page.body, r#"data-build=""#, "\"").unwrap();
    assert!(!build.is_empty());
    let plan = jon.get("/plan").await;
    assert_eq!(between(&plan.body, r#"data-build=""#, "\""), Some(build));

    // A saved form goes to a page, and a refused form is an answer without an address.
    let fields = [("name", "Boats")];
    let saved = jon.submit("/categories", "/categories", &fields).await;
    assert_eq!(saved.location(), "/categories");
    assert!(!saved.headers.contains_key("x-form-answer"));
    let refused = jon.submit("/categories", "/categories", &fields).await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(refused.headers.contains_key("x-form-answer"));
    let stale = jon.post("/categories", &fields).await;
    assert_eq!(stale.status, StatusCode::FORBIDDEN);
}
