use askama::Template;
use axum::{
    Extension,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    response::{Html, IntoResponse, Response},
};

use serde::Deserialize;

use super::{AppState, Csrf, Me, Result, Token, address::Address, render};
use crate::{
    accounts::{self, Listed},
    auth::User,
    household as people, sync,
    transactions::{self, Filter, Transaction},
    ui,
};

/// What the sidebar around every signed-in page needs.
pub struct Shell {
    pub csrf: String,
    pub people: Vec<User>,
    pub names: String,
    pub host: String,
}

impl Shell {
    pub async fn load(app: &super::App, headers: &HeaderMap, csrf: String) -> Result<Self> {
        let people = people::users(&app.db).await?;
        let names: Vec<&str> = people.iter().map(|p| p.name.as_str()).collect();
        Ok(Self {
            csrf,
            names: ui::list_names(&names),
            host: Address::of(&app.config, headers).host,
            people,
        })
    }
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
) -> Result {
    let everything = Filter::default();
    let mut recent = transactions::list(&app.db, &everything).await?;
    recent.truncate(5);
    let connections = sync::statuses(&app.db).await?;
    render(Home {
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
