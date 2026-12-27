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

#[tokio::test]
async fn a_backup_is_made_every_night_and_old_ones_go() {
    use straightline::{db, nightly};
    let server = Server::start().await;
    let (pool, config) = (&server.app.db, &server.app.config);
    let mine = db::back_up_now(pool, config).await.unwrap();
    assert!(nightly::is_late(&db::backups(config).unwrap()));
    let now = jiff::ZonedDateTime::now();
    for _ in 0..2 {
        nightly::tick(pool, config, &now).await.unwrap();
    }
    let all = db::backups(config).unwrap();
    assert_eq!(all.len(), 2, "one a night");
    assert!(!nightly::is_late(&all));

    // Twenty more nights, each older than the last.
    for days in 1..=20_u64 {
        let path = config
            .backups()
            .join(format!("straightline-v1-{days}-nightly.db"));
        std::fs::write(&path, "made up").unwrap();
        let time = std::time::SystemTime::now() - std::time::Duration::from_secs(days * 86_400);
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(time).unwrap();
    }
    let tomorrow = now.checked_add(jiff::ToSpan::days(1)).unwrap();
    nightly::tick(pool, config, &tomorrow).await.unwrap();
    let all = db::backups(config).unwrap();
    assert_eq!(all.len(), nightly::KEPT + 1);
    assert!(mine.exists(), "copies that people make stay");
    assert!(
        all.iter()
            .any(|b| b.name == "straightline-v1-12-nightly.db")
    );
    assert!(
        !all.iter()
            .any(|b| b.name == "straightline-v1-13-nightly.db")
    );

    // One that fails leaves nothing behind that looks like a backup.
    pool.close().await;
    let next = tomorrow.checked_add(jiff::ToSpan::days(1)).unwrap();
    assert!(nightly::tick(pool, config, &next).await.is_err());
    assert_eq!(db::backups(config).unwrap().len(), nightly::KEPT + 1);
}

#[tokio::test]
async fn each_person_chooses_how_the_app_looks() {
    let server = Server::start().await;
    let mut jon = server.ready().await;
    let usual = "class=\"theme-auto accent-violet\"";
    assert!(server.browser().get("/sign-in").await.body.contains(usual));
    assert!(jon.get("/plan").await.body.contains(usual));
    let path = "/settings/look";
    let fields = [("mode", "dark"), ("accent", "teal")];
    jon.submit(path, path, &fields).await.location();
    let page = jon.get("/plan").await.body;
    assert!(page.contains("class=\"theme-dark accent-teal\""));
    assert!(jon.get("/settings").await.body.contains("Dark"));

    // The menu under a person's name changes light or dark, and leaves the color alone.
    let menu = jon.get("/plan").await.body;
    for words in [
        r#"popovertarget="me""#,
        "People in your household",
        "Sign out",
    ] {
        assert!(menu.contains(words), "{words}");
    }
    for (mode, classes) in [("light", "theme-light"), ("dark", "theme-dark")] {
        let done = jon.submit("/plan", path, &[("mode", mode)]).await;
        assert_eq!(done.location(), "/settings/look?done=saved");
        let page = jon.get("/plan").await.body;
        assert!(page.contains(&format!("class=\"{classes} accent-teal\"")));
    }

    // Only names that the styles know get into the page.
    for (mode, accent) in [("x\" onload=\"x", "teal"), ("dark", "pink"), ("dark", "")] {
        let fields = [("mode", mode), ("accent", accent)];
        let page = jon.submit(path, path, &fields).await;
        assert_ne!(page.status, StatusCode::SEE_OTHER, "{mode} {accent}");
    }
    let page = jon.get("/plan").await.body;
    assert!(page.contains("class=\"theme-dark accent-teal\""));

    // Someone else in the household starts with the usual look, and so does a signed-out page.
    sqlx::query("INSERT INTO users (username, name, password_hash, created_at) VALUES ('sam', 'Sam', 'x', 0)")
        .execute(&server.app.db)
        .await
        .unwrap();
    let sam: String =
        sqlx::query_scalar("SELECT theme || ' ' || accent FROM users WHERE username = 'sam'")
            .fetch_one(&server.app.db)
            .await
            .unwrap();
    assert_eq!(sam, "auto violet");
    assert!(server.browser().get("/sign-in").await.body.contains(usual));
}

#[tokio::test]
async fn one_color_is_left_of_the_two_that_people_had() {
    let db = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    sqlx::raw_sql("CREATE TABLE users (id INTEGER PRIMARY KEY)")
        .execute(&db)
        .await
        .unwrap();
    sqlx::raw_sql(include_str!("../migrations/0013_theme.sql"))
        .execute(&db)
        .await
        .unwrap();
    let before = [
        ("auto", "violet", "ink", "violet"),
        ("auto", "gold", "teal", "gold"),
        ("auto", "violet", "teal", "teal"),
        ("light", "magenta", "teal", "magenta"),
        ("dark", "magenta", "teal", "teal"),
    ];
    for (mode, light, dark, _) in before {
        sqlx::query("INSERT INTO users (theme, light_accent, dark_accent) VALUES (?, ?, ?)")
            .bind(mode)
            .bind(light)
            .bind(dark)
            .execute(&db)
            .await
            .unwrap();
    }
    sqlx::raw_sql(include_str!("../migrations/0014_one_accent.sql"))
        .execute(&db)
        .await
        .unwrap();
    let after: Vec<String> = sqlx::query_scalar("SELECT accent FROM users ORDER BY id")
        .fetch_all(&db)
        .await
        .unwrap();
    assert_eq!(after, before.map(|(_, _, _, kept)| kept));
}
