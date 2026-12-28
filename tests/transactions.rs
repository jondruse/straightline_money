mod common;

use axum::http::StatusCode;
use common::Server;
use jiff::civil::{Date, date};
use sqlx::SqlitePool;
use straightline::{
    accounts::{self, Kind, NewAccount},
    categories, demo,
    import::{self, Incoming, Source, Statement},
    money::{Currency, Money},
    transactions::{self, Decision, Filter, Transaction},
};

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

fn item(id: &str, day: Date, cents: i64, description: &str) -> Incoming {
    Incoming {
        provider_id: id.into(),
        day,
        amount: Money::usd(cents),
        description: description.into(),
        pending: false,
        category: None,
        raw: id.into(),
    }
}

async fn save(db: &SqlitePool, account: i64, transactions: Vec<Incoming>) {
    let statement = Statement {
        source: Source {
            name: "test",
            updates: true,
        },
        transactions,
        balance: None,
        complete_since: None,
    };
    import::import(db, account, &statement).await.unwrap();
}

/// The transaction with this description.
async fn get(db: &SqlitePool, description: &str) -> Transaction {
    let filter = Filter {
        q: description.into(),
        ..Default::default()
    };
    let mut found = transactions::list(db, &filter).await.unwrap();
    assert_eq!(found.len(), 1, "{description}");
    found.remove(0)
}

async fn category_of(db: &SqlitePool, description: &str) -> Option<String> {
    get(db, description).await.category.map(|c| c.name)
}

async fn category(db: &SqlitePool, name: &str) -> i64 {
    let all = categories::all(db).await.unwrap();
    all.iter().find(|c| c.name == name).unwrap().id
}

/// Spent and came in, in cents.
async fn flows(db: &SqlitePool, filter: &Filter) -> (i64, i64) {
    let (_, _, totals) = transactions::totals(db, filter).await.unwrap();
    totals
        .first()
        .map_or((0, 0), |t| (t.spent.minor, t.came_in.minor))
}

const DAY: Date = date(2026, 12, 20);

#[tokio::test]
async fn rules_sort_new_and_old_transactions_and_the_longest_wins() {
    let server = Server::start().await;
    let db = &server.app.db;
    let checking = account(db, "Checking", Kind::Checking).await;
    save(db, checking, vec![item("1", DAY, -100, "CORNER MARKET 1")]).await;
    let (groceries, gas) = (category(db, "Groceries").await, category(db, "Gas").await);
    assert!(
        categories::add_rule(db, "corner market", groceries)
            .await
            .unwrap()
    );
    assert!(
        categories::add_rule(db, "Corner Market Fuel", gas)
            .await
            .unwrap()
    );
    let new = vec![
        item("2", DAY, -100, "CORNER MARKET 2"),
        item("3", DAY, -100, "CORNER MARKET FUEL"),
        item("4", DAY, -100, "TEA HOUSE"),
    ];
    save(db, checking, new).await;
    let is = async |text: &str| category_of(db, text).await.unwrap_or_default();
    assert_eq!(is("CORNER MARKET 1").await, "Groceries");
    assert_eq!(is("CORNER MARKET 2").await, "Groceries");
    assert_eq!(is("CORNER MARKET FUEL").await, "Gas");
    assert_eq!(is("TEA HOUSE").await, "");

    // Changing a rule, or removing it, sorts everything again.
    assert!(
        categories::add_rule(db, "CORNER MARKET", gas)
            .await
            .unwrap()
    );
    assert_eq!(is("CORNER MARKET 1").await, "Gas");
    let rules = categories::rules(db).await.unwrap();
    assert_eq!(rules.len(), 2);
    assert_eq!((rules[0].used, rules[1].used), (2, 1));
    categories::delete_rule(db, rules[0].id).await.unwrap();
    assert_eq!(is("CORNER MARKET 1").await, "");
    assert!(!categories::add_rule(db, "tea", 999).await.unwrap());
}

#[tokio::test]
async fn nothing_overwrites_what_a_person_chose() {
    let server = Server::start().await;
    let db = &server.app.db;
    let checking = account(db, "Checking", Kind::Checking).await;
    let savings = account(db, "Savings", Kind::Savings).await;
    let mut bought = vec![
        item("1", DAY, -100, "TEA HOUSE A"),
        item("2", DAY, -100, "TEA HOUSE B"),
        item("3", DAY, -500, "TRANSFER TO SAVINGS"),
    ];
    save(db, checking, bought.clone()).await;
    let (gifts, dining) = (category(db, "Gifts").await, category(db, "Dining").await);
    for (text, decision) in [
        ("TEA HOUSE A", Decision::Category(gifts)),
        ("TEA HOUSE B", Decision::NoCategory),
        ("TRANSFER TO SAVINGS", Decision::Category(gifts)),
    ] {
        let id = get(db, text).await.id;
        assert!(transactions::decide(db, id, decision).await.unwrap());
    }

    categories::add_rule(db, "tea house", dining).await.unwrap();
    categories::add_rule(db, "transfer", dining).await.unwrap();
    // The bank changes its wording and category, and a match for the transfer arrives.
    for new in &mut bought {
        new.description += " X";
        new.category = Some("Groceries".into());
    }
    save(db, checking, bought).await;
    let half = vec![item("s", DAY, 500, "TRANSFER FROM CHECKING")];
    save(db, savings, half).await;

    assert_eq!(category_of(db, "TEA HOUSE A X").await.unwrap(), "Gifts");
    assert_eq!(category_of(db, "TEA HOUSE B X").await, None);
    let kept = get(db, "TRANSFER TO SAVINGS X").await;
    assert_eq!(kept.category.unwrap().name, "Gifts");
    assert!(!kept.is_transfer);
    assert!(!get(db, "TRANSFER FROM CHECKING").await.is_transfer);
}

#[tokio::test]
async fn categories_in_a_file_are_used_until_a_rule_says_otherwise() {
    let server = Server::start().await;
    let db = &server.app.db;
    let checking = account(db, "Checking", Kind::Checking).await;
    let mut new = item("1", DAY, -100, "TEA HOUSE");
    new.category = Some("Food & Drink".into());
    let mut odd = item("2", DAY, -100, "PIE SHOP");
    odd.category = Some("Unheard of".into());
    save(db, checking, vec![new, odd]).await;
    assert_eq!(category_of(db, "TEA HOUSE").await.unwrap(), "Dining");
    assert_eq!(category_of(db, "PIE SHOP").await, None);
    let gifts = category(db, "Gifts").await;
    categories::add_rule(db, "tea", gifts).await.unwrap();
    assert_eq!(category_of(db, "TEA HOUSE").await.unwrap(), "Gifts");
    // Without the category and its rules, the file's own word is back.
    categories::delete(db, gifts).await.unwrap();
    assert_eq!(category_of(db, "TEA HOUSE").await.unwrap(), "Dining");
}

#[tokio::test]
async fn moves_between_own_accounts_do_not_count() {
    let server = Server::start().await;
    let db = &server.app.db;
    let checking = account(db, "Everyday", Kind::Checking).await;
    let savings = account(db, "Rainy Day", Kind::Savings).await;
    let card = account(db, "Card", Kind::CreditCard).await;
    let loan = account(db, "Home Loan", Kind::Mortgage).await;
    let out = vec![
        item("1", DAY, -30_000, "Online move to Rainy Day"),
        item("2", DAY, -50_000, "CARD AUTOPAY"),
        item("3", DAY, -2_000, "LUNCH"),
        item("4", DAY, -215_000, "HOME LOAN PAYMENT"),
        item("5", DAY, 420_000, "PAYCHECK"),
        item("6", date(2026, 12, 1), -7_000, "TRANSFER OUT"),
    ];
    save(db, checking, out).await;
    let arrived = vec![
        item("1", date(2026, 12, 22), 30_000, "DEPOSIT"),
        // Too long after the money left.
        item("2", DAY, 7_000, "TRANSFER IN"),
    ];
    save(db, savings, arrived).await;
    let on_card = vec![
        item("1", date(2026, 12, 23), 50_000, "THANK YOU"),
        item("2", DAY, -6_000, "SHOES"),
        // The same amount as the lunch, and nothing to do with it.
        item("3", DAY, 2_000, "SHOE RETURN"),
    ];
    save(db, card, on_card).await;
    let on_loan = vec![
        item("1", DAY, 215_000, "PAYMENT RECEIVED"),
        item("2", DAY, -131_250, "LOAN COST"),
    ];
    save(db, loan, on_loan).await;

    let moved = get(db, "Online move").await;
    assert!(moved.is_transfer);
    assert_eq!(moved.place(), "Everyday to Rainy Day");
    assert_eq!(get(db, "DEPOSIT").await.place(), "Everyday to Rainy Day");
    assert!(get(db, "AUTOPAY").await.is_transfer && get(db, "THANK YOU").await.is_transfer);
    for text in [
        "LUNCH",
        "SHOE RETURN",
        "HOME LOAN PAYMENT",
        "TRANSFER OUT",
        "TRANSFER IN",
    ] {
        assert!(!get(db, text).await.is_transfer, "{text}");
    }
    // A refund counts as money in until it has a spending category, and then lowers spending.
    let shopping = category(db, "Shopping").await;
    let everything = Filter::default();
    assert_eq!(
        flows(db, &everything).await,
        (2_000 + 215_000 + 6_000 + 7_000, 420_000 + 7_000 + 2_000)
    );
    categories::add_rule(db, "shoe return", shopping)
        .await
        .unwrap();
    assert_eq!(
        flows(db, &everything).await,
        (215_000 + 6_000 + 7_000, 420_000 + 7_000)
    );
}

#[tokio::test]
async fn people_can_mark_and_unmark_transfers() {
    let server = Server::start().await;
    let db = &server.app.db;
    let a = account(db, "Aaa", Kind::Checking).await;
    let b = account(db, "Bbb", Kind::Savings).await;
    save(db, a, vec![item("1", DAY, -900, "MONEY OUT")]).await;
    save(db, b, vec![item("1", DAY, 900, "MONEY IN")]).await;
    let (out, into) = (get(db, "MONEY OUT").await.id, get(db, "MONEY IN").await.id);
    assert!(!get(db, "MONEY OUT").await.is_transfer);
    transactions::decide(db, out, Decision::Transfer)
        .await
        .unwrap();
    assert_eq!(get(db, "MONEY IN").await.place(), "Aaa to Bbb");
    assert_eq!(flows(db, &Filter::default()).await, (0, 0));

    // Undoing it on either half lets go of both, and it isn't matched again.
    transactions::decide(db, into, Decision::NoCategory)
        .await
        .unwrap();
    assert!(!get(db, "MONEY IN").await.is_transfer);
    let kept = get(db, "MONEY OUT").await;
    assert!(kept.is_transfer && kept.other_account.is_none());
    transactions::decide(db, out, Decision::NoCategory)
        .await
        .unwrap();
    save(db, a, vec![item("2", DAY, -1, "OTHER")]).await;
    assert_eq!(flows(db, &Filter::default()).await, (901, 900));
}

#[tokio::test]
async fn a_match_ends_when_an_amount_changes() {
    let server = Server::start().await;
    let db = &server.app.db;
    let a = account(db, "Aaa", Kind::Checking).await;
    let b = account(db, "Bbb", Kind::Savings).await;
    save(db, a, vec![item("1", DAY, -900, "TRANSFER OUT")]).await;
    save(db, b, vec![item("1", DAY, 900, "TRANSFER IN")]).await;
    assert!(get(db, "TRANSFER IN").await.is_transfer);
    save(db, a, vec![item("1", DAY, -950, "TRANSFER OUT")]).await;
    assert!(!get(db, "TRANSFER IN").await.is_transfer);
    assert!(!get(db, "TRANSFER OUT").await.is_transfer);
}

#[tokio::test]
async fn the_list_can_be_searched_and_filtered() {
    let server = Server::start().await;
    let db = &server.app.db;
    let a = account(db, "Aaa", Kind::Checking).await;
    let b = account(db, "Bbb", Kind::CreditCard).await;
    let first = vec![
        item("1", DAY, -8412, "Corner Market"),
        item("2", date(2026, 11, 2), -100, "100% Tea_House"),
    ];
    save(db, a, first).await;
    save(db, b, vec![item("1", DAY, -5000, "Shoes")]).await;
    categories::add_rule(db, "shoes", category(db, "Shopping").await)
        .await
        .unwrap();
    let shopping = category(db, "Shopping").await.to_string();
    let count = async |filter: Filter| transactions::list(db, &filter).await.unwrap().len();
    let f = Filter::default;
    assert_eq!(count(f()).await, 3);
    assert_eq!(
        count(Filter {
            q: "market".into(),
            ..f()
        })
        .await,
        1
    );
    assert_eq!(
        count(Filter {
            q: "$84.12".into(),
            ..f()
        })
        .await,
        1
    );
    assert_eq!(
        count(Filter {
            q: "%".into(),
            ..f()
        })
        .await,
        1
    );
    assert_eq!(
        count(Filter {
            q: "' OR 1=1 --".into(),
            ..f()
        })
        .await,
        0
    );
    assert_eq!(
        count(Filter {
            account: b.to_string(),
            ..f()
        })
        .await,
        1
    );
    assert_eq!(
        count(Filter {
            account: "x".into(),
            ..f()
        })
        .await,
        0
    );
    assert_eq!(
        count(Filter {
            month: "2026-11".into(),
            ..f()
        })
        .await,
        1
    );
    assert_eq!(
        count(Filter {
            category: shopping,
            ..f()
        })
        .await,
        1
    );
    assert_eq!(
        count(Filter {
            category: "none".into(),
            ..f()
        })
        .await,
        2
    );
    assert_eq!(
        count(Filter {
            page: "2".into(),
            ..f()
        })
        .await,
        0
    );
}

#[tokio::test]
async fn the_demo_household_spends_what_the_designs_say() {
    let server = Server::start().await;
    let db = &server.app.db;
    demo::fill(db, date(2026, 12, 26)).await.unwrap();
    let december = Filter {
        month: "2026-12".into(),
        ..Default::default()
    };
    let (spent, came_in) = flows(db, &december).await;
    // The design shows $6,110.
    assert!((600_000..=620_000).contains(&spent), "{spent}");
    assert_eq!(came_in, 2 * 420_000);
    let transfers = Filter {
        category: "transfer".into(),
        ..Default::default()
    };
    let (count, _, _) = transactions::totals(db, &transfers).await.unwrap();
    let halves: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM transactions WHERE description LIKE 'Transfer %'
         OR description LIKE '%Card Payment' OR description = 'Payment, thank you'",
    )
    .fetch_one(db)
    .await
    .unwrap();
    assert_eq!(count as i64, halves);
}

#[tokio::test]
async fn choosing_a_category_in_the_list_offers_a_rule() {
    let server = Server::start().await;
    let db = &server.app.db;
    let mut jon = server.ready().await;
    let a = account(db, "Aaa", Kind::Checking).await;
    let new = vec![
        item("1", DAY, -100, "CORNER MARKET 1"),
        item("2", DAY, -200, "CORNER MARKET 2"),
        item("3", DAY, -300, "<b>PIE & CO"),
    ];
    save(db, a, new).await;
    let page = jon.get("/transactions").await;
    assert!(page.body.contains("CORNER MARKET 1") && page.body.contains("$6.00"));
    assert!(!page.body.contains("<b>PIE"));

    let id = get(db, "CORNER MARKET 1").await.id;
    let groceries = category(db, "Groceries").await.to_string();
    let token = page.token();
    jon.headers.push(("hx-request".into(), "true".into()));
    let path = format!("/transactions/{id}");
    let back = "/transactions?q=corner";
    let fields = [
        ("category", groceries.as_str()),
        ("back", back),
        ("csrf", &token),
    ];
    let part = jon.post(&path, &fields).await;
    assert_eq!(part.status, StatusCode::OK);
    assert!(part.body.contains("That changes 1 more."));
    // The totals follow the filter that the list has.
    assert!(part.body.contains("<b>$3.00</b>"));
    // The page of one transaction also sends its form with htmx, but then goes back.
    jon.headers.push(("hx-boosted".into(), "true".into()));
    assert_eq!(jon.post(&path, &fields).await.location(), back);
    jon.headers.truncate(jon.headers.len() - 2);

    let rule = [
        ("text", "CORNER MARKET"),
        ("category", groceries.as_str()),
        ("back", back),
        ("csrf", &token),
    ];
    assert_eq!(jon.post("/rules", &rule).await.location(), back);
    assert_eq!(
        category_of(db, "CORNER MARKET 2").await.unwrap(),
        "Groceries"
    );
    // Without scripts, and with a link that leads elsewhere.
    let fields = [
        ("category", "transfer"),
        ("back", "//evil.example"),
        ("csrf", &token),
    ];
    assert_eq!(jon.post(&path, &fields).await.location(), "/transactions");
    for (category, status) in [
        ("999", StatusCode::FORBIDDEN),
        ("junk", StatusCode::BAD_REQUEST),
    ] {
        let page = jon
            .post(&path, &[("category", category), ("csrf", &token)])
            .await;
        assert_eq!(page.status, status);
    }
    assert_eq!(
        jon.get("/transactions/999").await.status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn one_transaction_can_teach_a_rule_from_its_page() {
    let server = Server::start().await;
    let db = &server.app.db;
    let mut jon = server.ready().await;
    let a = account(db, "Aaa", Kind::Checking).await;
    let new = vec![
        item("1", DAY, -100, "TEA HOUSE 1"),
        item("2", DAY, -200, "TEA HOUSE 2"),
    ];
    save(db, a, new).await;
    let path = format!("/transactions/{}", get(db, "TEA HOUSE 1").await.id);
    assert!(jon.get(&path).await.body.contains(r#"value="TEA HOUSE""#));
    let dining = category(db, "Dining").await.to_string();
    let mut fields = [
        ("category", dining.as_str()),
        ("always", "yes"),
        ("text", "x"),
    ];
    let page = jon.submit(&path, &path, &fields).await;
    assert_eq!(page.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(category_of(db, "TEA HOUSE 1").await, None);
    fields[2].1 = "TEA HOUSE";
    let without = [
        ("category", "none"),
        ("always", "yes"),
        ("text", "TEA HOUSE"),
    ];
    let page = jon.submit(&path, &path, &without).await;
    assert_eq!(page.status, StatusCode::UNPROCESSABLE_ENTITY);
    jon.submit(&path, &path, &fields).await.location();
    assert_eq!(category_of(db, "TEA HOUSE 2").await.unwrap(), "Dining");
}

#[tokio::test]
async fn categories_can_be_added_renamed_and_deleted() {
    let server = Server::start().await;
    let db = &server.app.db;
    let mut jon = server.ready().await;
    let page = "/categories";
    let a = account(db, "Aaa", Kind::Checking).await;
    save(db, a, vec![item("1", DAY, -100, "VET CLINIC 1")]).await;
    assert!(jon.get(page).await.body.contains("VET CLINIC</span>"));

    jon.submit(page, page, &[("name", "Pets")]).await.location();
    for name in ["pets", " ", "GROCERIES"] {
        let again = jon.submit(page, page, &[("name", name)]).await;
        assert_eq!(again.status, StatusCode::UNPROCESSABLE_ENTITY, "{name}");
    }
    let id = category(db, "Pets").await;
    let text = id.to_string();
    let rule = [("text", "vet"), ("category", text.as_str())];
    assert_eq!(jon.submit(page, "/rules", &rule).await.location(), page);
    let rename = format!("{page}/{id}/rename");
    jon.submit(page, &rename, &[("name", "Animals")])
        .await
        .location();
    assert_eq!(category_of(db, "VET").await.unwrap(), "Animals");
    let taken = jon.submit(page, &rename, &[("name", "Gas")]).await;
    assert_eq!(taken.status, StatusCode::UNPROCESSABLE_ENTITY);
    let delete = format!("{page}/{id}/delete");
    jon.submit(page, &delete, &[]).await.location();
    assert_eq!(category_of(db, "VET").await, None);
    assert!(categories::rules(db).await.unwrap().is_empty());
}

#[tokio::test]
async fn older_data_is_sorted_when_the_server_starts() {
    let server = Server::start().await;
    let db = &server.app.db;
    let a = account(db, "Aaa", Kind::Checking).await;
    let b = account(db, "Bbb", Kind::Savings).await;
    save(db, a, vec![item("1", DAY, -900, "TRANSFER OUT")]).await;
    save(db, b, vec![item("1", DAY, 900, "TRANSFER IN")]).await;
    sqlx::query(
        "UPDATE transactions SET is_transfer = 0, transfer_with = NULL, transfer_by = NULL",
    )
    .execute(db)
    .await
    .unwrap();
    db.close().await;
    let server = Server::start_in(server.dir).await;
    assert!(get(&server.app.db, "TRANSFER IN").await.is_transfer);
}
