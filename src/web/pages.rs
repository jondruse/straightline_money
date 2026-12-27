use anyhow::Context;
use askama::Template;
use axum::{
    Extension,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{Html, IntoResponse, Redirect, Response},
};

use jiff::civil::Date;

use super::{AppState, Csrf, Result, SESSION_COOKIE, Token, cookie, render};
use crate::{
    auth::{self, User},
    household as people, recurring,
    theme::{self, Theme},
    ui,
};

/// What the sidebar around every signed-in page needs.
pub struct Shell {
    /// Whoever is signed in.
    pub me: User,
    pub csrf: String,
    pub people: Vec<User>,
    pub names: String,
    /// How many recurring payments need a look.
    pub attention: usize,
    pub theme: Theme,
}

impl Shell {
    pub async fn load(app: &super::App, headers: &HeaderMap, csrf: String) -> Result<Self> {
        let people = people::users(&app.db).await?;
        let items = recurring::load(&app.db).await?;
        let names: Vec<&str> = people.iter().map(|p| p.name.as_str()).collect();
        let token = cookie(headers, SESSION_COOKIE).unwrap_or_default();
        let session = auth::find_session(&app.db, &token).await?;
        Ok(Self {
            me: session.context("the session just ended")?.user,
            theme: theme::of_session(&app.db, &token).await?,
            csrf,
            names: ui::list_names(&names),
            attention: recurring::attention(&items, today()),
            people,
        })
    }

    /// The number of the color for the person who is signed in, the same as on the household page.
    pub fn color(&self) -> usize {
        let place = self.people.iter().position(|p| p.id == self.me.id);
        place.unwrap_or(0) % 6
    }
}

/// Today, in the server's time zone.
pub fn today() -> Date {
    jiff::ZonedDateTime::now().date()
}

/// The first page after a login. The page with a summary is a part of it now, but may come back.
pub async fn first() -> Redirect {
    Redirect::temporary("/plan")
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
