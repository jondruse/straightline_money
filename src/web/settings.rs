//! Everything that can be set, in one place, and what the server itself is set to.

use askama::Template;
use axum::{
    Extension, Form,
    extract::{Query, State},
    http::HeaderMap,
    response::{IntoResponse, Redirect},
};
use serde::Deserialize;

use super::{
    App, AppState, Csrf, Me, Result, SESSION_COOKIE, Token, cookie, is_https,
    pages::{self, Shell},
    render, render_with_problems, set_session,
};
use crate::{
    accounts,
    auth::{self, User},
    categories, db, feed, household as people, nightly, send,
    sync::{self, Status},
    theme::{self, Theme},
    ui,
};

/// How many backups the page lists.
const LISTED: usize = 5;

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Shown {
    /// What was just done.
    done: String,
}

#[derive(Template)]
#[template(path = "settings.html")]
struct Page {
    shell: Shell,
    me: User,
    has_feed: bool,
    invites: usize,
    categories: usize,
    rules: usize,
    banks: Vec<Status>,
    /// Where alerts go, such as "Email and ntfy".
    places: String,
    place_problem: bool,
    time_zone: String,
    backup_late: bool,
}

pub async fn page(
    State(app): AppState,
    Extension(me): Me,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
) -> Result {
    let places = send::destinations(&app.db).await?;
    let mut names: Vec<&str> = places.iter().map(|p| p.name()).collect();
    names.sort_unstable();
    names.dedup();
    let invites = people::invites(&app.db).await?;
    render(Page {
        shell: Shell::load(&app, &headers, csrf).await?,
        has_feed: feed::token(&app.db, me.id).await?.is_some(),
        me,
        invites: invites.iter().filter(|i| !i.expired()).count(),
        categories: categories::all(&app.db).await?.len(),
        rules: categories::rules(&app.db).await?.len(),
        banks: sync::statuses(&app.db).await?,
        places: ui::list_names(&names),
        place_problem: places.iter().any(|p| p.problem().is_some()),
        time_zone: time_zone(),
        backup_late: nightly::is_late(&db::backups(&app.config)?),
    })
}

fn time_zone() -> String {
    let zone = jiff::tz::TimeZone::system();
    zone.iana_name().unwrap_or("UTC").replace('_', " ")
}

#[derive(Default)]
struct Problems {
    name: Option<&'static str>,
    username: Option<&'static str>,
    current: Option<String>,
    password: Option<String>,
}

#[derive(Template)]
#[template(path = "settings_you.html")]
struct YouPage {
    shell: Shell,
    /// As saved, for password managers.
    me: User,
    name: String,
    username: String,
    problems: Problems,
    /// Other browsers where this person is signed in.
    others: i64,
    done: String,
}

async fn you(app: &App, headers: &HeaderMap, csrf: String, me: User) -> Result<YouPage> {
    let token = cookie(headers, SESSION_COOKIE).unwrap_or_default();
    Ok(YouPage {
        shell: Shell::load(app, headers, csrf).await?,
        name: me.name.clone(),
        username: me.username.clone(),
        others: auth::other_sessions(&app.db, me.id, &token).await?,
        me,
        problems: Problems::default(),
        done: String::new(),
    })
}

pub async fn you_page(
    State(app): AppState,
    Extension(me): Me,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Query(shown): Query<Shown>,
) -> Result {
    let page = you(&app, &headers, csrf, me).await?;
    render(YouPage {
        done: shown.done,
        ..page
    })
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct NameForm {
    name: String,
    username: String,
}

pub async fn save_you(
    State(app): AppState,
    Extension(me): Me,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Form(form): Form<NameForm>,
) -> Result {
    let (name, username) = (form.name.trim(), form.username.trim());
    let mut problems = Problems {
        name: people::name_problem(name),
        username: people::username_problem(username),
        ..Default::default()
    };
    if problems.name.is_none() && problems.username.is_none() {
        if people::rename(&app.db, me.id, name, username).await? {
            return Ok(Redirect::to("/settings/you?done=saved").into_response());
        }
        problems.username = Some("Someone here already has that username.");
    }
    let page = you(&app, &headers, csrf, me).await?;
    render_with_problems(YouPage {
        name: name.to_owned(),
        username: username.to_owned(),
        problems,
        ..page
    })
}

#[derive(Template)]
#[template(path = "settings_look.html")]
struct LookPage {
    shell: Shell,
    done: String,
}

pub async fn look_page(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Query(shown): Query<Shown>,
) -> Result {
    render(LookPage {
        shell: Shell::load(&app, &headers, csrf).await?,
        done: shown.done,
    })
}

/// The menu of a person sends only light or dark, so the color stays as it is.
#[derive(Deserialize)]
pub struct Look {
    mode: String,
    accent: Option<String>,
}

pub async fn save_look(
    State(app): AppState,
    Extension(me): Me,
    headers: HeaderMap,
    Form(look): Form<Look>,
) -> Result {
    let token = cookie(&headers, SESSION_COOKIE).unwrap_or_default();
    let before = theme::of_session(&app.db, &token).await?;
    let look = Theme {
        mode: look.mode,
        accent: look.accent.unwrap_or(before.accent),
    };
    if !theme::choose(&app.db, me.id, &look).await? {
        return Ok(pages::stale_form());
    }
    Ok(Redirect::to("/settings/look?done=saved").into_response())
}

/// Has no `Debug`, so the passwords can't be logged by accident.
#[derive(Deserialize, Default)]
#[serde(default)]
pub struct PasswordForm {
    current: String,
    password: String,
}

pub async fn change_password(
    State(app): AppState,
    Extension(me): Me,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Form(form): Form<PasswordForm>,
) -> Result {
    let mut problems = Problems {
        password: auth::password_problem(&form.password),
        ..Default::default()
    };
    if problems.password.is_none() {
        // The same limit as signing in, so an open browser is no way around it.
        if let Err(seconds) = app.throttle.start(&me.username) {
            problems.current = Some(format!(
                "Too many wrong passwords. Try again in {seconds} seconds."
            ));
        } else if form.current.chars().count() <= auth::MAX_PASSWORD
            && app
                .passwords
                .matches(form.current, auth::password_hash(&app.db, me.id).await?)
                .await?
        {
            app.throttle.succeed(&me.username);
            let hash = app.passwords.hash(form.password).await?;
            let token = auth::change_password(&app.db, me.id, &hash).await?;
            let mut response = Redirect::to("/settings/you?done=password").into_response();
            set_session(&mut response, &token, is_https(&headers));
            return Ok(response);
        } else {
            problems.current = Some("That isn’t your current password.".to_owned());
        }
    }
    let page = you(&app, &headers, csrf, me).await?;
    render_with_problems(YouPage { problems, ..page })
}

pub async fn sign_out_others(
    State(app): AppState,
    Extension(me): Me,
    headers: HeaderMap,
) -> Result {
    let token = cookie(&headers, SESSION_COOKIE).unwrap_or_default();
    auth::end_other_sessions(&app.db, me.id, &token).await?;
    Ok(Redirect::to("/settings/you?done=others").into_response())
}

#[derive(Template)]
#[template(path = "settings_server.html")]
struct ServerPage {
    shell: Shell,
    time_zone: String,
    time: String,
    /// The address for links, if one is set.
    address: Option<String>,
    currency: String,
    database: String,
    database_size: String,
    key_file: String,
    backup_folder: String,
    backups: Vec<db::Backup>,
    is_late: bool,
    kept: usize,
    more_backups: usize,
    version: &'static str,
    done: String,
}

pub async fn server_page(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Query(shown): Query<Shown>,
) -> Result {
    let config = &app.config;
    let mut backups = db::backups(config)?;
    let is_late = nightly::is_late(&backups);
    let more_backups = backups.len().saturating_sub(LISTED);
    backups.truncate(LISTED);
    let size = std::fs::metadata(config.database())?.len();
    render(ServerPage {
        shell: Shell::load(&app, &headers, csrf).await?,
        time_zone: time_zone(),
        time: jiff::ZonedDateTime::now().strftime("%-I:%M %p").to_string(),
        address: config.public_url.clone(),
        currency: accounts::main_currency(&app.db).await?.code().to_owned(),
        database: config.database().display().to_string(),
        database_size: ui::bytes(size),
        key_file: config.key_file.display().to_string(),
        backup_folder: config.backups().display().to_string(),
        backups,
        more_backups,
        is_late,
        kept: nightly::KEPT,
        version: env!("CARGO_PKG_VERSION"),
        done: shown.done,
    })
}

pub async fn back_up(State(app): AppState) -> Result {
    db::back_up_now(&app.db, &app.config).await?;
    Ok(Redirect::to("/settings/server?done=backup").into_response())
}
