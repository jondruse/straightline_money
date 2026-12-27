use askama::Template;
use axum::{
    Extension,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    response::{Html, IntoResponse, Response},
};

use jiff::{ToSpan, civil::Date};
use serde::Deserialize;

use super::{AppState, Csrf, Me, Result, Token, address::Address, render, spending, worth};
use crate::{
    accounts::{self, Listed},
    auth::User,
    budget::{self, Books, Budget, Part},
    forecast, household as people,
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
    accounts: Vec<Listed>,
    needs_someone: bool,
    imported: Imported,
    recent: Vec<Transaction>,
    count: usize,
    subscriptions: Option<recurring::Cost>,
    /// Net worth over time, if any balance is known.
    worth: Option<worth::Card>,
    /// This month's spending next to last month's.
    spending: Option<spending::Card>,
    /// What is due in the next week.
    week: Option<Week>,
    /// Flexible spending this month, if there is a budget.
    budget: Option<Budget>,
    /// The month to set a first budget for, if there is none.
    to_plan: Option<Date>,
    /// The latest price increase that nobody has dealt with.
    went_up: Option<Increase>,
}

struct Week {
    due: Vec<Due>,
    /// All of it together, unless the currencies differ.
    total: Option<Money>,
    /// The account that will hold the least, and how much.
    lowest: Option<(String, Money, Date)>,
}

struct Due {
    id: i64,
    name: String,
    look: String,
    price: String,
    day: Date,
}

impl Week {
    async fn load(app: &super::App, items: &[recurring::Item]) -> Result<Option<Self>> {
        let today = today();
        let end = today.saturating_add(7.days());
        let mut due = Vec::new();
        let mut total: Option<Money> = None;
        let mut same_currency = true;
        for item in items {
            for day in item.due(today, end) {
                due.push(Due {
                    id: item.id,
                    name: item.name.clone(),
                    look: item.look().to_owned(),
                    price: item.price(),
                    day,
                });
                let sum = total.get_or_insert(item.money(0));
                same_currency &= sum.currency == item.currency;
                sum.minor = sum.minor.saturating_add(item.cents());
            }
        }
        if due.is_empty() {
            return Ok(None);
        }
        due.sort_by_key(|d| d.day);
        let accounts = forecast::load(&app.db, items, today, end).await?;
        let lowest = accounts.iter().filter_map(|a| {
            let (day, minor) = a.lowest(today, end)?;
            Some((
                a.kind != accounts::Kind::Checking || minor >= 0,
                a,
                day,
                minor,
            ))
        });
        // One that runs out comes first. Otherwise it's the one that pays for most things.
        let lowest = lowest.min_by_key(|(is_fine, ..)| *is_fine);
        Ok(Some(Self {
            due,
            total: total.filter(|_| same_currency),
            lowest: lowest.map(|(_, a, day, minor)| (a.name.clone(), a.money(minor), day)),
        }))
    }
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

pub async fn home(
    State(app): AppState,
    Extension(me): Me,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Query(imported): Query<Imported>,
    Query(asked): Query<worth::Asked>,
) -> Result {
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
    let books = Books::load(&app.db, today()).await?;
    let budget = books.month(budget::first(today()));
    let next = budget::month_to_plan(today());
    render(Home {
        worth: worth::card(&app, &asked, "/").await?,
        spending: spending::card(&app).await?,
        week: Week::load(&app, &items).await?,
        to_plan: books.number(next).is_none().then_some(next),
        budget: Some(budget).filter(|b| b.number.is_some()),
        went_up: increases.max_by_key(|i| i.day),
        subscriptions: recurring::cost(&items, recurring::Kind::Subscription),
        needs_someone: connections.iter().any(sync::Status::needs_someone),
        count: transactions::totals(&app.db, &everything).await?.0,
        recent,
        accounts: accounts::list(&app.db).await?,
        imported,
        shell: Shell::load(&app, &headers, csrf).await?,
        me,
        today: jiff::ZonedDateTime::now()
            .strftime("%A, %B %-d")
            .to_string(),
    })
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
