mod common;

use axum::http::StatusCode;
use common::{
    Browser, Server,
    bank::{self, Bank, pending, posted},
};
use serde_json::json;
use sqlx::SqlitePool;
use straightline::{
    accounts, now,
    sync::{Outcome, Problem},
    transactions::{self, Decision, Filter, Transaction},
};

/// Two banks. The second has a card.
async fn a_bank() -> Bank {
    let bank = Bank::open().await;
    bank.add_bank("C1", "First Prairie Bank");
    bank.add_bank("C2", "Northline Card");
    bank.add_account("C1", "A1", "Everyday Checking", "6480.22");
    bank.add_account("C2", "A2", "Cash Back Card", "-1284.60");
    bank.set(
        "A1",
        vec![
            posted("T1", 60, "-84.12", "CORNER MARKET 1"),
            posted("T2", 3, "4200.00", "PAYCHECK"),
            posted("T3", 2, "-500.00", "CARD PAYMENT"),
        ],
    );
    bank.set("A2", vec![posted("T1", 1, "500.00", "THANK YOU")]);
    bank
}

async fn connect(jon: &mut Browser, bank: &Bank, code: &str) -> String {
    let token = bank.token(code);
    let fields = [("token", token.as_str())];
    let page = jon.submit("/connect", "/connect", &fields).await;
    page.location().to_owned()
}

/// A server that is connected to a bank, and the connection's ID.
async fn connected(bank: &Bank) -> (Server, Browser, i64) {
    let server = Server::start().await;
    let mut jon = server.ready().await;
    connect(&mut jon, bank, "one").await;
    let id = sqlx::query_scalar("SELECT id FROM connections")
        .fetch_one(&server.app.db)
        .await
        .unwrap();
    (server, jon, id)
}

async fn list(db: &SqlitePool) -> Vec<Transaction> {
    transactions::list(db, &Filter::default()).await.unwrap()
}

async fn find(db: &SqlitePool, text: &str) -> Option<Transaction> {
    let mut all = list(db).await;
    all.retain(|t| t.description.contains(text));
    assert!(all.len() < 2, "{text} is here twice");
    all.pop()
}

async fn number(db: &SqlitePool, query: &'static str) -> i64 {
    sqlx::query_scalar(query).fetch_one(db).await.unwrap()
}

const DONE: Outcome = Outcome::Done { new_accounts: 0 };

#[tokio::test]
async fn a_pasted_token_brings_in_accounts_and_transactions() {
    let bank = a_bank().await;
    let server = Server::start().await;
    let db = &server.app.db;
    let mut jon = server.ready().await;
    assert_eq!(connect(&mut jon, &bank, "one").await, "/accounts?found=2");
    let all = accounts::list(db).await.unwrap();
    let shown: Vec<String> = all
        .iter()
        .map(|a| {
            let bank = a.institution.as_deref().unwrap_or_default();
            let balance = a.balance.unwrap();
            format!("{} {} {bank} {balance}", a.name, a.kind.name())
        })
        .collect();
    assert_eq!(
        shown,
        [
            "Everyday Checking checking First Prairie Bank $6,480.22",
            "Cash Back Card credit_card Northline Card −$1,284.60",
        ]
    );
    assert_eq!(list(db).await.len(), 4);
    // The card payment is matched across the two banks.
    assert!(find(db, "THANK YOU").await.unwrap().is_transfer);
    let page = jon.get("/accounts?found=2").await;
    assert!(page.body.contains("We found 2 accounts") && page.body.contains("$5,196"));
    // The request asks for pending ones too, and for no more than SimpleFIN allows.
    let query = bank.change(|i| i.requests[0].clone());
    assert!(query.contains("version=2") && query.contains("pending=1"));
    let start = bank::number(&query, "start-date").unwrap();
    assert!((88..90).contains(&((now() - start) / 86_400)));
    // That takes two requests, and nothing is said to be missing.
    assert_eq!(bank.requests(), 2);
    assert_eq!(number(db, "SELECT COUNT(*) FROM sync_notes").await, 0);
}

#[tokio::test]
async fn syncing_again_adds_only_what_is_new() {
    let bank = a_bank().await;
    let (server, _, id) = connected(&bank).await;
    let db = &server.app.db;
    assert_eq!(server.app.syncer.sync_now(id).await.unwrap(), DONE);
    assert_eq!(list(db).await.len(), 4);
    // Only the latest days are asked for, and older ones stay.
    let query = bank.change(|i| i.requests[2].clone());
    let start = bank::number(&query, "start-date").unwrap();
    assert!((9..15).contains(&((now() - start) / 86_400)), "{query}");
    bank.set("A2", vec![posted("T9", 0, "-12.00", "TEA HOUSE")]);
    assert_eq!(server.app.syncer.sync_now(id).await.unwrap(), DONE);
    assert_eq!(list(db).await.len(), 5);
}

#[tokio::test]
async fn a_new_account_gets_its_whole_history() {
    let bank = a_bank().await;
    let (server, _, id) = connected(&bank).await;
    bank.add_account("C1", "A3", "Savings", "10");
    bank.set("A3", vec![posted("T1", 80, "10.00", "FIRST DEPOSIT")]);
    let outcome = server.app.syncer.sync_now(id).await.unwrap();
    assert_eq!(outcome, Outcome::Done { new_accounts: 1 });
    assert!(find(&server.app.db, "FIRST DEPOSIT").await.is_some());
}

#[tokio::test]
async fn pending_transactions_post_disappear_and_come_back() {
    let bank = a_bank().await;
    let (server, _, id) = connected(&bank).await;
    let (db, syncer) = (&server.app.db, &server.app.syncer);
    let hold = |id: &str| pending(id, "-60.00", "FUEL STOP HOLD");
    let meal = pending("P2", "-25.00", "NOODLE HOUSE");
    bank.set("A2", vec![hold("P1"), meal]);
    syncer.sync_now(id).await.unwrap();
    let fuel = find(db, "FUEL").await.unwrap();
    let noodles = find(db, "NOODLE").await.unwrap();
    assert!(fuel.pending && noodles.pending);
    let gifts = number(db, "SELECT id FROM categories WHERE name = 'Gifts'").await;
    let choice = Decision::Category(gifts);
    transactions::decide(db, noodles.id, choice).await.unwrap();

    // Both disappear for a while, and count toward nothing.
    bank.set("A2", vec![]);
    syncer.sync_now(id).await.unwrap();
    assert!(find(db, "FUEL").await.is_none() && find(db, "NOODLE").await.is_none());
    let (_, _, totals) = transactions::totals(db, &Filter::default()).await.unwrap();
    assert_eq!(totals[0].spent.minor, 8412);
    // The original record is still kept.
    assert_eq!(number(db, "SELECT COUNT(*) FROM imported_records").await, 6);

    // The meal posts with a new ID and new words. It's the same entry, with the choice kept.
    bank.set(
        "A2",
        vec![posted("T8", 0, "-25.00", "NOODLES INC 0042 SPRINGFIELD")],
    );
    syncer.sync_now(id).await.unwrap();
    let meal = find(db, "NOODLES INC").await.unwrap();
    assert_eq!(meal.id, noodles.id);
    assert!(!meal.pending);
    assert_eq!(meal.category.unwrap().name, "Gifts");
    assert!(find(db, "FUEL").await.is_none());
}

#[tokio::test]
async fn nothing_disappears_when_the_bank_says_that_something_is_missing() {
    let bank = a_bank().await;
    let (server, _, id) = connected(&bank).await;
    let db = &server.app.db;
    bank.set("A2", vec![pending("P1", "-60.00", "FUEL STOP")]);
    server.app.syncer.sync_now(id).await.unwrap();
    bank.set("A2", vec![]);
    for error in [
        json!({"code": "act.missingdata", "msg": "Not all <b>here</b>", "account_id": "A2"}),
        json!({"code": "con.auth", "msg": "Sign in again", "conn_id": "C2"}),
        json!({"code": "gen.", "msg": "A slow day"}),
    ] {
        bank.change(|i| i.errors = vec![error]);
        server.app.syncer.sync_now(id).await.unwrap();
        assert!(find(db, "FUEL").await.is_some());
    }
    bank.change(|i| i.errors.clear());
    server.app.syncer.sync_now(id).await.unwrap();
    assert!(find(db, "FUEL").await.is_none());
}

#[tokio::test]
async fn messages_from_the_bank_are_shown_and_escaped() {
    let bank = a_bank().await;
    bank.add_bank("C3", "Lakeshore Credit Union");
    let error = |code: &str, msg: &str| json!({"code": code, "msg": msg, "conn_id": "C3"});
    bank.change(|i| {
        i.errors = vec![
            error("con.auth", "<script>alert(1)</script> may need attention"),
            json!({"code": "gen.", "msg": "Too many requests"}),
        ]
    });
    let (_server, mut jon, _) = connected(&bank).await;
    let page = jon.get("/accounts").await;
    assert!(
        page.body
            .contains("needs you</span><span class=\"mut\">Sign in to it again at SimpleFIN")
    );
    assert!(page.body.contains("Too many requests"));
    assert!(!page.body.contains("<script>alert"));
    for path in ["/plan", "/overview"] {
        let page = jon.get(path).await.body;
        assert!(page.contains("A bank connection needs you"), "{path}");
    }
}

#[tokio::test]
async fn tokens_that_do_not_work_are_explained() {
    let bank = a_bank().await;
    let (server, mut jon, _) = connected(&bank).await;
    let down = bank.token("down");
    let used = bank.token("one");
    for (token, words) in [
        ("nonsense", "This doesn’t look complete"),
        ("", "This doesn’t look complete"),
        (used.as_str(), "SimpleFIN didn’t accept this token"),
        (down.as_str(), "SimpleFIN didn’t answer"),
    ] {
        let page = jon
            .submit("/connect", "/connect", &[("token", token)])
            .await;
        assert_eq!(page.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(page.body.contains(words), "{words}");
    }
    let page = jon
        .submit("/connect", "/connect", &[("token", &used)])
        .await;
    assert!(page.body.contains("Someone else may have"));
    assert_eq!(
        number(&server.app.db, "SELECT COUNT(*) FROM connections").await,
        1
    );
}

#[tokio::test]
async fn a_failed_sync_changes_nothing_and_waits_longer_each_time() {
    let bank = a_bank().await;
    let (server, mut jon, id) = connected(&bank).await;
    let (db, syncer) = (&server.app.db, &server.app.syncer);
    let wait = async || (number(db, "SELECT next_at FROM connections").await - now()) / 3600;
    assert_eq!(wait().await, 24);
    bank.change(|i| i.status = Some(502));
    for hours in [1, 2, 4, 8, 24, 24] {
        let outcome = syncer.sync_now(id).await.unwrap();
        assert_eq!(outcome, Outcome::Failed(Problem::Unreachable));
        // Up to ten minutes are added, and rounding may take a second.
        assert!((hours - 1..=hours).contains(&wait().await), "{hours}");
    }
    for (status, problem) in [(403, Problem::Refused), (402, Problem::Unpaid)] {
        bank.change(|i| i.status = Some(status));
        let outcome = syncer.sync_now(id).await.unwrap();
        assert_eq!(outcome, Outcome::Failed(problem));
    }
    bank.change(|i| (i.status, i.body) = (None, Some("<html>Sorry</html>".into())));
    let outcome = syncer.sync_now(id).await.unwrap();
    assert_eq!(outcome, Outcome::Failed(Problem::Unreadable));
    assert_eq!(list(db).await.len(), 4);
    assert!(jon.get("/accounts").await.body.contains("couldn’t be read"));
    bank.change(|i| i.body = None);
    assert_eq!(syncer.sync_now(id).await.unwrap(), DONE);
    assert!(!jon.get("/accounts").await.body.contains("couldn’t be read"));
}

#[tokio::test]
async fn syncs_by_itself_once_a_day_and_people_cannot_ask_too_often() {
    let bank = a_bank().await;
    let (server, mut jon, id) = connected(&bank).await;
    let (db, syncer) = (&server.app.db, &server.app.syncer);
    syncer.sync_due().await.unwrap();
    assert_eq!(bank.requests(), 2);
    sqlx::query("UPDATE connections SET next_at = ?")
        .bind(now())
        .execute(db)
        .await
        .unwrap();
    syncer.sync_due().await.unwrap();
    syncer.sync_due().await.unwrap();
    assert_eq!(bank.requests(), 3);
    let path = format!("/connections/{id}/sync");
    let mut last = String::new();
    for _ in 0..20 {
        let page = jon.submit("/accounts", &path, &[]).await;
        last = page.location().to_owned();
    }
    assert_eq!(last, "/accounts?checked=soon");
    assert_eq!(bank.requests(), 16);
}

#[tokio::test]
async fn the_access_link_is_encrypted_and_never_shown() {
    let bank = a_bank().await;
    let (server, mut jon, _) = connected(&bank).await;
    let sealed: Vec<u8> = sqlx::query_scalar("SELECT access FROM connections")
        .fetch_one(&server.app.db)
        .await
        .unwrap();
    let mut places = vec![sealed];
    for path in ["/plan", "/overview", "/accounts", "/connect"] {
        places.push(jon.get(path).await.body.into_bytes());
    }
    for file in std::fs::read_dir(server.dir.path().join("data")).unwrap() {
        let path = file.unwrap().path();
        if path.is_file() {
            places.push(std::fs::read(path).unwrap());
        }
    }
    assert!(places.len() >= 5);
    for place in places {
        for secret in [bank::USER, "s3cret", "simplefin/claim"] {
            let bytes = secret.as_bytes();
            assert!(!place.windows(bytes.len()).any(|w| w == bytes), "{secret}");
        }
    }
}

#[tokio::test]
async fn a_lost_key_is_explained_and_a_new_token_or_the_old_key_fixes_it() {
    let bank = a_bank().await;
    let (server, _, id) = connected(&bank).await;
    let key_file = server.app.config.key_file.clone();
    let old_key = std::fs::read(&key_file).unwrap();
    std::fs::remove_file(&key_file).unwrap();
    server.app.db.close().await;

    let server = Server::start_in(server.dir).await;
    let outcome = server.app.syncer.sync_now(id).await.unwrap();
    assert_eq!(outcome, Outcome::Failed(Problem::Locked));
    let mut jon = server.browser();
    let sign_in = [("username", "jon"), ("password", common::PASSWORD)];
    jon.submit("/sign-in", "/sign-in", &sign_in).await;
    let page = jon.get("/accounts").await;
    assert!(page.body.contains("The key on this server has changed"));

    // The saved key makes it work again.
    server.app.db.close().await;
    let new_key = std::fs::read(&key_file).unwrap();
    std::fs::write(&key_file, old_key).unwrap();
    let server = Server::start_in(server.dir).await;
    assert_eq!(server.app.syncer.sync_now(id).await.unwrap(), DONE);

    // So does a new token, which takes the place of the old connection.
    server.app.db.close().await;
    std::fs::write(&key_file, new_key).unwrap();
    let server = Server::start_in(server.dir).await;
    let mut jon = server.browser();
    jon.submit("/sign-in", "/sign-in", &sign_in).await;
    let (token, id) = (bank.token("two"), id.to_string());
    let fields = [("token", token.as_str()), ("replace", id.as_str())];
    let page = jon.submit("/connect", "/connect", &fields).await;
    assert_eq!(page.location(), "/accounts?checked=done");
    let db = &server.app.db;
    assert_eq!(number(db, "SELECT COUNT(*) FROM connections").await, 1);
    assert_eq!(accounts::list(db).await.unwrap().len(), 2);
    assert_eq!(list(db).await.len(), 4);
}

#[tokio::test]
async fn disconnecting_keeps_the_data_and_connecting_again_finds_it() {
    let bank = a_bank().await;
    let (server, mut jon, id) = connected(&bank).await;
    let db = &server.app.db;
    let path = format!("/connections/{id}/disconnect");
    assert_eq!(
        jon.submit("/accounts", &path, &[]).await.location(),
        "/accounts"
    );
    assert_eq!(number(db, "SELECT COUNT(*) FROM connections").await, 0);
    assert_eq!(list(db).await.len(), 4);
    assert_eq!(server.app.syncer.sync_now(id).await.unwrap(), Outcome::Gone);
    let to = connect(&mut jon, &bank, "two").await;
    assert_eq!(to, "/accounts?checked=done");
    assert_eq!(accounts::list(db).await.unwrap().len(), 2);
    assert_eq!(list(db).await.len(), 4);
}

#[tokio::test]
async fn a_deleted_account_stays_away_until_someone_wants_it_back() {
    let bank = a_bank().await;
    let (server, mut jon, id) = connected(&bank).await;
    let db = &server.app.db;
    let all = accounts::list(db).await.unwrap();
    let card = all.iter().find(|a| a.name == "Cash Back Card").unwrap().id;
    let path = format!("/accounts/{card}/delete");
    let page = jon.get(&path).await.body;
    assert!(page.contains("the next sync doesn’t bring this account back"));
    jon.submit(&path, &path, &[("sure", "yes")])
        .await
        .location();
    assert!(!find(db, "CARD PAYMENT").await.unwrap().is_transfer);
    assert!(find(db, "THANK YOU").await.is_none());
    // Nothing about it comes in, not even a message.
    bank.change(|i| {
        let note = json!({"code": "act.failed", "msg": "Try later", "account_id": "A2"});
        i.errors = vec![note];
    });
    for _ in 0..2 {
        let outcome = server.app.syncer.sync_now(id).await.unwrap();
        assert_eq!(outcome, Outcome::Done { new_accounts: 0 });
    }
    assert_eq!(accounts::list(db).await.unwrap().len(), 1);
    assert_eq!(number(db, "SELECT COUNT(*) FROM sync_notes").await, 0);
    // Its bank has no accounts now, but that's no reason to ask for the whole history.
    let page = jon.get("/accounts").await.body;
    assert!(page.contains("The next sync adds it again") && page.contains("Sync it again"));
    let again = [("id", "A2")];
    jon.submit("/accounts", "/accounts/deleted/restore", &again)
        .await
        .location();
    let outcome = server.app.syncer.sync_now(id).await.unwrap();
    assert_eq!(outcome, Outcome::Done { new_accounts: 1 });
    assert!(find(db, "THANK YOU").await.is_some());
    assert!(find(db, "CARD PAYMENT").await.unwrap().is_transfer);
}

#[tokio::test]
async fn types_can_be_corrected_and_accounts_switched_off() {
    let bank = a_bank().await;
    bank.add_account("C1", "A3", "Blue Truck", "900.00");
    let (server, mut jon, _) = connected(&bank).await;
    let db = &server.app.db;
    let id = |all: &[accounts::Listed], name: &str| all.iter().find(|a| a.name == name).unwrap().id;
    let all = accounts::list(db).await.unwrap();
    let truck = format!("/accounts/{}", id(&all, "Blue Truck"));
    let fields = [("kind", "loan"), ("tracked", "yes")];
    jon.submit("/accounts", &truck, &fields).await.location();
    // A loan is a debt, whichever sign the bank uses.
    let all = accounts::list(db).await.unwrap();
    assert_eq!(all[2].balance.unwrap().minor, -90_000);

    // Without the card, its payment is money that left.
    assert!(find(db, "CARD PAYMENT").await.unwrap().is_transfer);
    let card = format!("/accounts/{}", id(&all, "Cash Back Card"));
    let off = [("kind", "credit_card")];
    jon.submit("/accounts", &card, &off).await.location();
    assert_eq!(accounts::list(db).await.unwrap().len(), 2);
    assert!(find(db, "THANK YOU").await.is_none());
    assert!(!find(db, "CARD PAYMENT").await.unwrap().is_transfer);
    assert!(jon.get("/accounts").await.body.contains("Cash Back Card"));
    let bad = jon.submit("/accounts", &card, &[("kind", "yacht")]).await;
    assert_eq!(bad.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn a_synced_account_can_be_combined_with_one_from_a_file() {
    let bank = a_bank().await;
    let server = Server::start().await;
    let db = &server.app.db;
    let mut jon = server.ready().await;
    let day = |ago: i64| {
        let at = jiff::Timestamp::from_second(now() / 86_400 * 86_400 - ago * 86_400).unwrap();
        at.strftime("%Y-%m-%d").to_string()
    };
    // The same three as the bank has, one a day off, and an older one.
    let file = format!(
        "Date,Description,Amount\n{},Corner Market,-84.12\n{},Paycheck,4200.00\n\
         {},Card payment,-500.00\n{},Old Shoes,-70.00\n",
        day(60),
        day(4),
        day(2),
        day(300)
    );
    let review = jon.upload("bank.csv", file.as_bytes()).await;
    let review = review.location().to_owned();
    let fields = [
        ("go", "yes"),
        ("account0", "new"),
        ("name0", "My Bank"),
        ("kind0", "checking"),
    ];
    jon.submit(&review, &review, &fields).await.location();
    let gifts = number(db, "SELECT id FROM categories WHERE name = 'Gifts'").await;
    let market = find(db, "Corner Market").await.unwrap();
    let choice = Decision::Category(gifts);
    transactions::decide(db, market.id, choice).await.unwrap();

    connect(&mut jon, &bank, "one").await;
    assert_eq!(list(db).await.len(), 8);
    let page = jon.get("/accounts").await;
    assert!(page.body.contains("Everyday Checking is the same as"));
    let all = accounts::list(db).await.unwrap();
    let (mine, synced) = (all[0].id, all[1].id);
    let path = format!("/accounts/{synced}/merge");
    let into = mine.to_string();
    jon.submit("/accounts", &path, &[("into", &into)])
        .await
        .location();

    let all = accounts::list(db).await.unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!((all[0].name.as_str(), all[0].transactions), ("My Bank", 4));
    assert_eq!(all[0].balance.unwrap().minor, 648_022);
    let market = find(db, "CORNER MARKET 1").await.unwrap();
    assert_eq!(market.category.unwrap().name, "Gifts");
    assert!(find(db, "THANK YOU").await.unwrap().is_transfer);
    // It stays up to date from here on, without doubles.
    let id = number(db, "SELECT id FROM connections").await;
    assert_eq!(server.app.syncer.sync_now(id).await.unwrap(), DONE);
    assert_eq!(list(db).await.len(), 5);
    // It can't be combined twice, or with itself.
    let again = jon.submit("/accounts", &path, &[("into", &into)]).await;
    assert_eq!(again.status, StatusCode::FORBIDDEN);
}
