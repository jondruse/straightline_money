mod common;

use axum::http::StatusCode;
use common::{Browser, Server};
use jiff::{
    ToSpan,
    civil::{Date, date},
};
use sqlx::SqlitePool;
use straightline::{
    accounts::{self, Kind as AccountKind, NewAccount},
    categories,
    cycles::Every,
    demo,
    import::{self, Incoming, Source, Statement},
    money::{Currency, Money},
    recurring::{self, Flag, Item, Kind, State},
    transactions::{self, Decision, Filter},
};

const TODAY: Date = date(2026, 12, 26);

fn ago(days: i64) -> Date {
    TODAY.saturating_sub(days.days())
}

async fn account(db: &SqlitePool, name: &str) -> i64 {
    let new = NewAccount {
        name,
        institution: None,
        kind: AccountKind::CreditCard,
        currency: Currency::USD,
        provider: None,
    };
    accounts::add(&mut db.acquire().await.unwrap(), &new)
        .await
        .unwrap()
}

/// Saves charges: how many days ago, how many cents, and the payee.
async fn charge(db: &SqlitePool, account: i64, charges: &[(i64, i64, &str)]) {
    let make = |(days, cents, payee): &(i64, i64, &str)| {
        let id = format!("{days} {cents} {payee}");
        Incoming {
            provider_id: id.clone(),
            day: ago(*days),
            amount: Money::usd(-cents),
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
        transactions: charges.iter().map(make).collect(),
        balance: None,
        complete_since: None,
    };
    import::import(db, account, &statement).await.unwrap();
}

async fn all(db: &SqlitePool) -> Vec<Item> {
    recurring::load(db).await.unwrap()
}

async fn one(db: &SqlitePool, name: &str) -> Item {
    let mut items = all(db).await;
    items.retain(|i| i.name == name);
    assert_eq!(items.len(), 1, "{name}");
    items.pop().unwrap()
}

fn flags(item: &Item) -> Vec<Flag> {
    item.flags(TODAY)
}

/// A purchase every few days, so that the account has news up to today.
const COFFEE: [(i64, i64, &str); 4] = [
    (100, 310, "A CAFE"),
    (61, 1275, "B DINER"),
    (17, 2210, "C BOOKS"),
    (0, 505, "D SNACKS"),
];

#[tokio::test]
async fn finds_what_the_design_shows_in_the_demo() {
    let server = Server::start().await;
    let db = &server.app.db;
    demo::fill(db, TODAY).await.unwrap();
    let items = all(db).await;
    let lines = |kind, state| {
        let mine = items.iter().filter(|i| i.kind == kind && i.state == state);
        let mut lines: Vec<String> = mine
            .map(|i| {
                let next = i.next(TODAY).map(|d| d.strftime("%b %-d").to_string());
                let next = next.unwrap_or_default();
                format!("{} {} {} {next}", i.name, i.every.name(), i.price())
            })
            .collect();
        lines.sort();
        lines
    };
    assert_eq!(
        lines(Kind::Subscription, State::Active),
        [
            "Cloud Locker month $9.99 Jan 14",
            "Ironworks Gym month $45.00 Jan 2",
            "News Daily week $4.00 Dec 30",
            "PlayPort month $14.99 Jan 19",
            "StreamBox month $17.99 Jan 23",
            "Tunewave Family month $16.99 Jan 8",
        ]
    );
    let bills = lines(Kind::Bill, State::Active);
    let names: Vec<&str> = bills
        .iter()
        .map(|b| b.split(" month").next().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "Car Loan Payment",
            "City Water",
            "Electric",
            "Home Loan Payment",
            "Internet",
            "Little Oaks Childcare",
            "Prairie Mutual Insurance",
        ]
    );
    let unsure: Vec<&str> = items
        .iter()
        .filter(|i| i.state == State::Unsure)
        .map(|i| i.name.as_str())
        .collect();
    assert_eq!(unsure, ["Corner Coffee"]);
    let cost = recurring::cost(&items).unwrap();
    let active: Vec<&Item> = items.iter().filter(|i| i.is_active()).collect();
    // What goes to a loan is not a cost. It's in the plan next to its loan.
    let costs: Vec<&&Item> = active.iter().filter(|i| i.loan.is_none()).collect();
    let year = costs.iter().map(|i| i.a_year().minor).sum();
    assert_eq!((cost.count, cost.a_year), (costs.len(), Money::usd(year)));
    let some = active.iter().filter(|i| i.is_subscription());
    assert_eq!(some.map(|i| i.a_year().minor).sum::<i64>(), 146_752);
    // The only news is the price of StreamBox.
    let news: Vec<Flag> = items.iter().flat_map(flags).collect();
    let up = Flag::WentUp {
        from: 1_599,
        to: 1_799,
        day: ago(3),
    };
    assert_eq!(news, [up]);
    assert_eq!(recurring::attention(&items, TODAY), 1);
}

#[tokio::test]
async fn finds_yearly_and_quarterly_ones_in_older_history() {
    let server = Server::start().await;
    let db = &server.app.db;
    let card = account(db, "Card").await;
    charge(db, card, &COFFEE).await;
    charge(
        db,
        card,
        &[
            (715, 9_900, "PENCIL CLUB 0119"),
            (350, 11_900, "PENCIL CLUB 0120"),
            (190, 3_000, "PEST PATROL"),
            (99, 3_000, "PEST PATROL"),
            (8, 3_000, "PEST PATROL"),
        ],
    )
    .await;
    let club = one(db, "Pencil Club").await;
    assert_eq!((club.every, club.state), (Every::Year, State::Active));
    let day = club.next(TODAY).unwrap();
    assert_eq!(flags(&club), [Flag::Renews { day }]);
    assert_eq!(club.a_month(), Money::usd(992));
    assert_eq!(club.prices().len(), 2);
    assert_eq!(one(db, "Pest Patrol").await.every, Every::Quarter);
}

#[tokio::test]
async fn tells_two_services_from_one_payee_apart() {
    let server = Server::start().await;
    let db = &server.app.db;
    let (first, second) = (account(db, "First").await, account(db, "Second").await);
    charge(db, first, &COFFEE).await;
    let shop = |days, cents| (days, cents, "FRUITSTORE BILL");
    charge(
        db,
        first,
        &[
            shop(65, 299),
            shop(50, 999),
            shop(35, 299),
            shop(20, 999),
            shop(4, 299),
        ],
    )
    .await;
    // The same service on two cards.
    for card in [first, second] {
        let offset = if card == first { 0 } else { 12 };
        let tune = |days: i64| (days + offset, 1_099, "SPOTIFY");
        charge(db, card, &[tune(66), tune(35), tune(5)]).await;
    }
    let items = all(db).await;
    let mut found: Vec<(&str, i64, usize)> = items
        .iter()
        .map(|i| (i.name.as_str(), i.cents(), i.charges.len()))
        .collect();
    found.sort();
    assert_eq!(
        found,
        [
            ("Fruitstore Bill", 299, 3),
            ("Fruitstore Bill", 999, 2),
            ("Spotify", 1_099, 3),
            ("Spotify", 1_099, 3),
        ]
    );
}

#[tokio::test]
async fn flags_new_and_missed_ones() {
    let server = Server::start().await;
    let db = &server.app.db;
    let card = account(db, "Card").await;
    charge(db, card, &COFFEE).await;
    charge(
        db,
        card,
        &[
            // Started lately.
            (40, 799, "DROPBOX"),
            (10, 799, "DROPBOX"),
            // Should have come 16 days ago.
            (106, 500, "SEED BOX"),
            (76, 500, "SEED BOX"),
            (46, 500, "SEED BOX"),
            (110, 299, "ICLOUD"),
            (80, 299, "ICLOUD"),
            (50, 299, "ICLOUD"),
            (20, 299, "ICLOUD"),
        ],
    )
    .await;
    assert_eq!(
        flags(&one(db, "Dropbox").await),
        [Flag::New { day: ago(40) }]
    );
    let seeds = one(db, "Seed Box").await;
    assert!(matches!(flags(&seeds)[..], [Flag::Missed { .. }]));
    assert_eq!(seeds.next(TODAY), None);
    let items = all(db).await;

    // Once dealt with, they don't come back.
    for item in &items {
        for flag in flags(item) {
            let day = flag.day().to_string();
            recurring::mark_seen(db, item.id, flag.name(), &day)
                .await
                .unwrap();
        }
    }
    assert_eq!(recurring::attention(&all(db).await, TODAY), 0);
}

#[tokio::test]
async fn a_file_that_ends_early_does_not_mean_a_missed_charge() {
    let server = Server::start().await;
    let db = &server.app.db;
    let card = account(db, "Card").await;
    charge(
        db,
        card,
        &[
            (130, 500, "SEED BOX"),
            (100, 500, "SEED BOX"),
            (72, 500, "SEED BOX"),
            (70, 90, "GUM"),
        ],
    )
    .await;
    let seeds = one(db, "Seed Box").await;
    assert_eq!(flags(&seeds), []);
    assert!(seeds.next(TODAY).unwrap() >= TODAY);
}

#[tokio::test]
async fn charges_after_cancelling_are_flagged() {
    let server = Server::start().await;
    let db = &server.app.db;
    let card = account(db, "Card").await;
    charge(db, card, &COFFEE).await;
    let gym = |days| (days, 4_500, "IRONWORKS GYM");
    charge(db, card, &[gym(70), gym(40)]).await;
    let id = one(db, "Ironworks Gym").await.id;
    recurring::cancel(db, id, ago(30)).await.unwrap();
    let items = all(db).await;
    assert_eq!(flags(&items[0]), []);
    assert!(recurring::cost(&items).is_none());
    charge(db, card, &[gym(9)]).await;
    let flag = Flag::StillCharged {
        day: ago(9),
        cents: 4_500,
    };
    assert_eq!(flags(&one(db, "Ironworks Gym").await), [flag]);
}

#[tokio::test]
async fn what_people_decide_stays() {
    let server = Server::start().await;
    let db = &server.app.db;
    let card = account(db, "Card").await;
    charge(db, card, &COFFEE).await;
    let club = |days, cents| (days, cents, "SOCK CLUB");
    charge(db, card, &[club(70, 900), club(40, 900)]).await;
    let id = one(db, "Sock Club").await.id;
    recurring::track(db, id, false).await.unwrap();
    // Neither a new charge nor a new price brings it back.
    charge(db, card, &[club(10, 1_100), club(25, 4_000)]).await;
    let sock = one(db, "Sock Club").await;
    assert_eq!((sock.id, sock.state), (id, State::Dismissed));
    // The other purchase isn't part of it.
    assert_eq!(sock.charges.len(), 3);
    assert_eq!(flags(&sock), []);
    recurring::track(db, id, true).await.unwrap();
    let sock = one(db, "Sock Club").await;
    assert_eq!(sock.price(), "$11.00");
    assert!(matches!(flags(&sock)[0], Flag::WentUp { from: 900, .. }));

    // Something undecided goes away with its charges.
    charge(
        db,
        card,
        &[
            (66, 200, "TEA BOX"),
            (36, 200, "TEA BOX"),
            (6, 200, "TEA BOX"),
        ],
    )
    .await;
    let filter = Filter {
        q: "TEA BOX".into(),
        ..Default::default()
    };
    for t in transactions::list(db, &filter).await.unwrap() {
        transactions::decide(db, t.id, Decision::Transfer)
            .await
            .unwrap();
    }
    assert!(all(db).await.iter().all(|i| i.name != "Tea Box"));
}

async fn add(jon: &mut Browser, fields: &[(&str, &str)]) -> String {
    let page = jon.submit("/recurring/new", "/recurring", fields).await;
    page.location().to_owned()
}

#[tokio::test]
async fn people_can_add_a_trial_and_its_charges_find_it() {
    let server = Server::start().await;
    let db = &server.app.db;
    let mut jon = server.ready().await;
    let card = account(db, "Card").await;
    let trial = straightline_today().saturating_add(5.days());
    let trial_day = trial.to_string();
    let fields = [
        ("name", "Paint Pals"),
        ("kind", "subscription"),
        ("every", "year"),
        ("amount", "$59.00"),
        ("payee", "PNTPLS"),
        ("trial", trial_day.as_str()),
        ("url", "https://paint.example/cancel"),
        ("notes", "Sam's <b>idea</b>"),
        ("owner", "1"),
    ];
    let path = add(&mut jon, &fields).await;
    let item = one(db, "Paint Pals").await;
    assert_eq!(item.owner.as_ref().unwrap().1, "Jon");
    let today = straightline_today();
    assert_eq!(item.next(today), Some(trial));
    assert_eq!(item.flags(today), [Flag::TrialEnds { day: trial }]);
    let page = jon.get("/recurring").await;
    assert!(page.body.contains("Your free trial of Paint Pals ends"));
    let page = jon.get(&path).await;
    assert!(page.body.contains("https://paint.example/cancel"));
    assert!(page.body.contains("Sam&#39;s &#60;b&#62;idea"));

    // One charge is enough, because someone said what it is.
    charge(db, card, &[(1, 5_900, "PNTPLS.COM 8005550100")]).await;
    assert_eq!(one(db, "Paint Pals").await.charges.len(), 1);

    let delete = format!("{path}/delete");
    jon.submit(&path, &delete, &[]).await.location();
    assert!(all(db).await.is_empty());
}

fn straightline_today() -> Date {
    jiff::ZonedDateTime::now().date()
}

#[tokio::test]
async fn mistakes_in_the_form_are_explained() {
    let server = Server::start().await;
    let mut jon = server.ready().await;
    for (field, value, words) in [
        ("name", " ", "Enter a name"),
        ("amount", "0", "Enter what it costs"),
        ("amount", "9.999", "Enter what it costs"),
        ("next", "soon", "Enter a day"),
        ("trial", "9999-01-01", "Enter a day"),
        ("url", "javascript:alert(1)", "Enter a web address"),
    ] {
        let mut fields = vec![("name", "Paint Pals"), ("every", "month"), ("amount", "5")];
        fields.retain(|f| f.0 != field);
        fields.push((field, value));
        let page = jon.submit("/recurring/new", "/recurring", &fields).await;
        assert_eq!(page.status, StatusCode::UNPROCESSABLE_ENTITY, "{value}");
        assert!(page.body.contains(words), "{value}");
    }
    assert!(all(&server.app.db).await.is_empty());
}

#[tokio::test]
async fn the_page_can_confirm_dismiss_and_cancel() {
    let server = Server::start().await;
    let db = &server.app.db;
    let mut jon = server.ready().await;
    demo::fill(db, straightline_today()).await.unwrap();
    let page = jon.get("/recurring").await;
    let cost = recurring::cost(&all(db).await).unwrap().a_month;
    let words = format!(">{}</span>", straightline::ui::whole(cost));
    assert!(page.body.contains(&words));
    assert!(page.body.contains("Is Corner Coffee recurring?"));
    assert!(page.body.contains("Looks right"));

    jon.submit("/recurring", "/recurring/confirm", &[])
        .await
        .location();
    assert!(!jon.get("/recurring").await.body.contains("Looks right"));
    let stream = one(db, "StreamBox").await;
    let (id, day) = (stream.id.to_string(), stream.charges[2].day.to_string());
    let fields = [("id", id.as_str()), ("flag", "went_up"), ("day", &day)];
    let page = jon.submit("/recurring", "/recurring/seen", &fields).await;
    assert_eq!(page.location(), "/recurring");
    let page = jon.get("/recurring").await.body;
    assert!(!page.contains("StreamBox went up"));

    let coffee = one(db, "Corner Coffee").await.id;
    let path = format!("/recurring/{coffee}/track");
    jon.submit("/recurring", &path, &[]).await.location();
    assert_eq!(one(db, "Corner Coffee").await.state, State::Dismissed);

    let play = one(db, "PlayPort").await.id;
    let page = format!("/recurring/{play}");
    let path = format!("{page}/cancel");
    jon.submit(&page, &path, &[]).await.location();
    let page = jon.get("/recurring").await;
    assert!(page.body.contains("Cancelled"));
    // Two that do the same are nothing to talk about.
    assert!(!page.body.contains("may do the same"));
}

#[tokio::test]
async fn the_details_of_one_stay_open_after_a_change() {
    let server = Server::start().await;
    let db = &server.app.db;
    let mut jon = server.ready().await;
    demo::fill(db, straightline_today()).await.unwrap();
    let id = one(db, "StreamBox").await.id;
    let back = format!("/recurring?open={id}#item-{id}");
    let open = format!("id=\"item-{id}\" name=\"item\" open>");
    assert!(!jon.get("/recurring").await.body.contains(&open));

    let path = format!("/recurring/{id}/remind");
    let saved = jon.submit("/recurring", &path, &[("remind", "yes")]).await;
    assert_eq!(saved.location(), back);
    assert_eq!(one(db, "StreamBox").await.kind, Kind::Bill);
    let page = jon.get(&format!("/recurring?open={id}")).await.body;
    assert!(page.contains(&open));
    jon.submit("/recurring", &path, &[]).await.location();
    assert_eq!(one(db, "StreamBox").await.kind, Kind::Subscription);

    // Without the switch in its fields, it's off. It then stays on the page, to turn on again.
    let path = format!("/recurring/{id}/track");
    let saved = jon.submit("/recurring", &path, &[("stay", "yes")]).await;
    assert_eq!(saved.location(), back);
    assert_eq!(one(db, "StreamBox").await.state, State::Dismissed);
    let page = jon.get(&format!("/recurring?open={id}")).await.body;
    assert!(page.contains(">Not counted</h2>") && page.contains(&open));
    let fields = [("stay", "yes"), ("tracked", "yes")];
    jon.submit("/recurring", &path, &fields).await.location();
    assert_eq!(one(db, "StreamBox").await.state, State::Active);
    for odd in ["x", "", "999999"] {
        let page = jon.get(&format!("/recurring?open={odd}")).await;
        assert_eq!(page.status, StatusCode::OK, "{odd}");
    }
}

#[tokio::test]
async fn the_switches_on_plan_stay_on_plan() {
    let server = Server::start().await;
    let db = &server.app.db;
    let mut jon = server.ready().await;
    demo::fill(db, straightline_today()).await.unwrap();
    let id = one(db, "Electric").await.id;
    let page = jon.get("/plan").await.body;
    // The row knows the day of the payment and the start of the period.
    let row = page.split(&format!("id=\"bill-{id}-")).nth(1).unwrap();
    let day = row.split('"').next().unwrap().to_owned();
    let from = row.split("name=\"from\" value=\"").nth(1).unwrap();
    let from = from.split('"').next().unwrap().to_owned();
    let back = format!("/plan?from={from}&bill={id}-{day}#bill-{id}-{day}");
    let place = [("stay", "plan"), ("day", &*day), ("from", &*from)];
    let open = format!("id=\"bill-{id}-{day}\"><details name=\"bill\" open>");
    assert!(!page.contains(&open));

    let before = one(db, "Electric").await.kind;
    assert_eq!(before, Kind::Bill);
    let path = format!("/recurring/{id}/remind");
    let saved = jon.submit("/plan", &path, &place).await;
    assert_eq!(saved.location(), back);
    assert_eq!(one(db, "Electric").await.kind, Kind::Subscription);
    let link = back.split('#').next().unwrap();
    assert!(jon.get(link).await.body.contains(&open));

    // It stays there when it doesn't count any more, to count it again.
    let path = format!("/recurring/{id}/track");
    let saved = jon.submit("/plan", &path, &place).await;
    assert_eq!(saved.location(), back);
    let page = jon.get(link).await.body;
    let left_out = format!("class=\"bill off\" id=\"bill-{id}-{day}\"");
    assert!(page.contains(&left_out) && page.contains("Not counted in your plan"));
    let plan = jon.get("/plan").await.body;
    assert!(!plan.contains(&format!("id=\"bill-{id}-")));
    let on = [&place[..], &[("tracked", "yes")]].concat();
    jon.submit("/plan", &path, &on).await.location();
    assert_eq!(one(db, "Electric").await.state, State::Active);

    // What isn't a day goes nowhere else.
    let odd = [("stay", "plan"), ("day", "//example.com"), ("from", "x")];
    let saved = jon.submit("/plan", &path, &odd).await;
    assert_eq!(saved.location(), format!("/recurring?open={id}#item-{id}"));
    for odd in ["x", "1-", "-", "999999-2027-01-02"] {
        let page = jon.get(&format!("/plan?bill={odd}")).await;
        assert_eq!(page.status, StatusCode::OK, "{odd}");
    }
}

#[tokio::test]
async fn the_page_agrees_with_the_plan_and_leaves_loans_to_it() {
    let server = Server::start().await;
    let db = &server.app.db;
    let mut jon = server.ready().await;
    let today = straightline_today();
    demo::fill(db, today).await.unwrap();
    let loan = one(db, "Car Loan Payment").await;
    assert!(loan.loan.is_some());
    let page = jon.get("/recurring").await.body;
    assert!(!page.contains(&format!("id=\"item-{}\"", loan.id)));
    assert!(!page.contains("Car Loan Payment"));
    let now = straightline::plan::Plan::load(db, today)
        .await
        .unwrap()
        .now();
    let due = now.money(now.still_due());
    assert!(page.contains(&format!(
        ">Before payday, {}",
        now.next_pay.unwrap().strftime("%b %-d")
    )));
    assert!(page.contains(&format!("<span class=\"pile-sum\">{due}</span>")));
    assert!(page.contains("<span class=\"payday\">Payday</span>"));
}

#[tokio::test]
async fn what_has_no_charges_left_waits_out_of_sight() {
    let server = Server::start().await;
    let db = &server.app.db;
    let card = account(db, "Card").await;
    let club = [(41, 900, "SOCK CLUB 12"), (11, 900, "SOCK CLUB 13")];
    charge(db, card, &club).await;
    let id = one(db, "Sock Club").await.id;
    recurring::track(db, id, false).await.unwrap();
    sqlx::query("DELETE FROM transactions")
        .execute(db)
        .await
        .unwrap();
    assert!(all(db).await.is_empty());
    // Once its charges are back, so is what someone decided about it.
    let again = account(db, "New card").await;
    charge(db, again, &club).await;
    assert_eq!(one(db, "Sock Club").await.state, State::Dismissed);
}

#[tokio::test]
async fn a_category_goes_to_its_charges() {
    let server = Server::start().await;
    let db = &server.app.db;
    let mut jon = server.ready().await;
    let card = account(db, "Card").await;
    charge(db, card, &COFFEE).await;
    charge(
        db,
        card,
        &[(41, 900, "SOCK CLUB 12"), (11, 900, "SOCK CLUB 13")],
    )
    .await;
    let id = one(db, "Sock Club").await.id;
    let known = categories::all(db).await.unwrap();
    let shopping = known.iter().find(|c| c.look == "shopping").unwrap().id;
    let path = format!("/recurring/{id}");
    let category = shopping.to_string();
    let fields = [
        ("name", "Socks"),
        ("kind", "bill"),
        ("every", "month"),
        ("category", category.as_str()),
    ];
    jon.submit(&path, &path, &fields).await.location();
    let filter = Filter {
        q: "SOCK CLUB".into(),
        ..Default::default()
    };
    for t in transactions::list(db, &filter).await.unwrap() {
        assert_eq!(t.category.unwrap().id, shopping);
    }
    // The new name and type stay after the next import.
    charge(db, card, &[(0, 100, "GUM")]).await;
    assert_eq!(one(db, "Socks").await.kind, Kind::Bill);
}
