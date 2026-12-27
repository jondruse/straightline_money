use askama::Template;
use axum::{
    Extension,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    response::{Html, IntoResponse, Response},
};

use jiff::civil::Date;
use serde::Deserialize;

use super::{
    AppState, Csrf, Me, Result, Token, UNTIL_COOKIE, address::Address, cookie, is_https, render,
    set_cookie, spending, worth,
};
use crate::{
    accounts::{self, Listed},
    auth::User,
    budget::{self, Books, Budget, Part},
    household as people,
    left::{self, Left, Until},
    money::Money,
    recurring,
    recurring::Flag,
    sync,
    transactions::{self, Filter, Transaction},
    ui,
};

/// What the sidebar around every signed-in page needs.
pub struct Shell {
    pub csrf: String,
    pub people: Vec<User>,
    pub names: String,
    pub host: String,
    /// How many subscriptions and bills need a look.
    pub attention: usize,
}

impl Shell {
    pub async fn load(app: &super::App, headers: &HeaderMap, csrf: String) -> Result<Self> {
        let people = people::users(&app.db).await?;
        let items = recurring::load(&app.db).await?;
        let names: Vec<&str> = people.iter().map(|p| p.name.as_str()).collect();
        Ok(Self {
            csrf,
            names: ui::list_names(&names),
            attention: recurring::attention(&items, today()),
            host: Address::of(&app.config, headers).host,
            people,
        })
    }
}

/// Today, in the server's time zone.
pub fn today() -> Date {
    jiff::ZonedDateTime::now().date()
}

#[derive(Template)]
#[template(path = "home.html")]
struct Home {
    shell: Shell,
    me: User,
    today: String,
    day: Date,
    accounts: Vec<Listed>,
    needs_someone: bool,
    imported: Imported,
    recent: Vec<Transaction>,
    count: usize,
    subscriptions: Option<recurring::Cost>,
    /// Net worth over time, if any balance is known.
    worth: Option<worth::Card>,
    /// Accounts that net worth leaves out, because they have no balance.
    uncounted: Vec<(i64, String)>,
    /// This month's spending next to last month's.
    spending: Option<spending::Card>,
    /// What is coming, and what is left to spend after it.
    left: Option<Left>,
    /// Flexible spending this month, if there is a budget.
    budget: Option<Budget>,
    /// The month to set a first budget for, if there is none.
    to_plan: Option<Date>,
    /// The latest price increase that nobody has dealt with.
    went_up: Option<Increase>,
}

struct Increase {
    id: i64,
    name: String,
    from: Money,
    to: Money,
    day: Date,
}

/// What an import just did, for a message at the top.
#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Imported {
    added: Option<usize>,
    skipped: usize,
}

/// How far ahead to look, if someone just chose it.
#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Ahead {
    until: String,
}

pub async fn home(
    State(app): AppState,
    Extension(me): Me,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Query(imported): Query<Imported>,
    Query(asked): Query<worth::Asked>,
    Query(ahead): Query<Ahead>,
) -> Result {
    let chosen = Until::from_name(&ahead.until);
    let known = cookie(&headers, UNTIL_COOKIE).and_then(|name| Until::from_name(&name));
    let until = chosen.or(known).unwrap_or_default();
    let everything = Filter::default();
    let mut recent = transactions::list(&app.db, &everything).await?;
    recent.truncate(5);
    let connections = sync::statuses(&app.db).await?;
    let items = recurring::load(&app.db).await?;
    let increases = items.iter().flat_map(|item| {
        let flags = item.flags(today()).into_iter();
        flags.filter_map(move |flag| match flag {
            Flag::WentUp { from, to, day } => Some(Increase {
                id: item.id,
                name: item.name.clone(),
                from: item.money(from),
                to: item.money(to),
                day,
            }),
            _ => None,
        })
    });
    let left = left::load(&app.db, &items, today(), until).await?;
    let books = Books::load(&app.db, today()).await?;
    let budget = books.month(budget::first(today()));
    let next = budget::month_to_plan(today());
    let accounts = accounts::list(&app.db).await?;
    let uncounted = accounts.iter().filter(|a| a.balance.is_none());
    let mut response = render(Home {
        uncounted: uncounted.map(|a| (a.id, a.name.clone())).collect(),
        worth: worth::card(&app, &asked, "/").await?,
        spending: spending::card(&app).await?,
        left,
        to_plan: books.number(next).is_none().then_some(next),
        budget: Some(budget).filter(|b| b.number.is_some()),
        went_up: increases.max_by_key(|i| i.day),
        subscriptions: recurring::cost(&items, recurring::Kind::Subscription),
        needs_someone: connections.iter().any(sync::Status::needs_someone),
        count: transactions::totals(&app.db, &everything).await?.0,
        recent,
        accounts,
        imported,
        shell: Shell::load(&app, &headers, csrf).await?,
        me,
        day: today(),
        today: jiff::ZonedDateTime::now()
            .strftime("%A, %B %-d")
            .to_string(),
    })?;
    if let Some(until) = chosen {
        const YEAR: i64 = 365 * 24 * 60 * 60;
        let https = is_https(&headers);
        set_cookie(&mut response, UNTIL_COOKIE, until.name(), Some(YEAR), https);
    }
    Ok(response)
}

#[derive(Template)]
#[template(path = "more.html")]
struct More {
    shell: Shell,
}

/// What doesn't fit in the bar at the bottom of a phone.
pub async fn more(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
) -> Result {
    let shell = Shell::load(&app, &headers, csrf).await?;
    render(More { shell })
}

#[derive(Template)]
#[template(path = "message.html")]
struct Message<'a> {
    title: &'a str,
    text: &'a str,
}

fn message(status: StatusCode, title: &str, text: &str) -> Response {
    match (Message { title, text }).render() {
        Ok(html) => (status, Html(html)).into_response(),
        Err(_) => status.into_response(),
    }
}

pub async fn not_found() -> Response {
    message(
        StatusCode::NOT_FOUND,
        "There’s nothing here",
        "The address may be mistyped, or the page may have moved.",
    )
}

pub fn stale_form() -> Response {
    message(
        StatusCode::FORBIDDEN,
        "That page was out of date",
        "Nothing was changed. Go back, reload the page and try again.",
    )
}

pub fn too_large() -> Response {
    message(
        StatusCode::PAYLOAD_TOO_LARGE,
        "That file is too large",
        "Files can be up to 10 MB. Try downloading a shorter period from your bank.",
    )
}

pub fn gone_file() -> Response {
    message(
        StatusCode::GONE,
        "That file isn’t here any more",
        "It was imported or cancelled, or it waited for more than a day. You can choose it again.",
    )
}

pub fn dead_link() -> Response {
    message(
        StatusCode::GONE,
        "This invite link no longer works",
        "Links work once and expire after a week. Ask whoever invited you for a new one.",
    )
}

pub fn something_broke() -> Response {
    message(
        StatusCode::INTERNAL_SERVER_ERROR,
        "Something went wrong",
        "The details are in the server’s log. Reloading the page may help.",
    )
}
