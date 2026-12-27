use askama::Template;
use axum::{
    Extension, Form,
    extract::State,
    http::HeaderMap,
    response::{IntoResponse, Redirect},
};
use serde::Deserialize;

use super::{
    App, AppState, Csrf, KEY_SHOWN, Me, Result, Token, address::Address, is_https, render,
    render_with_problems, set_session, to_front_door,
};
use crate::{
    auth::{self, User},
    db,
    household::{self as people, NewUser},
};

#[derive(Template, Default)]
#[template(path = "claim.html")]
struct ClaimPage {
    csrf: String,
    code: String,
    code_status: CodeStatus,
    name: String,
    username: String,
    code_problem: Option<&'static str>,
    name_problem: Option<&'static str>,
    username_problem: Option<&'static str>,
    password_problem: Option<String>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum CodeStatus {
    #[default]
    Unfinished,
    Matches,
    Wrong,
}

fn check(app: &App, typed: &str) -> CodeStatus {
    let code = auth::tidy_code(typed);
    match &app.setup_code {
        Some(real) if auth::same(real, &code) => CodeStatus::Matches,
        _ if code.len() >= 9 => CodeStatus::Wrong,
        _ => CodeStatus::Unfinished,
    }
}

/// The first login can be created only once, whatever code is used.
async fn is_claimed(app: &App) -> Result<bool> {
    Ok(app.setup_code.is_none() || people::has_users(&app.db).await?)
}

pub async fn claim_page(State(app): AppState, Extension(Csrf(csrf)): Token) -> Result {
    if is_claimed(&app).await? {
        return Ok(to_front_door(&app).await?.into_response());
    }
    render(ClaimPage {
        csrf,
        ..Default::default()
    })
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct CodeForm {
    code: String,
}

#[derive(Template)]
#[template(path = "_code_status.html")]
struct CodeBadge {
    code_status: CodeStatus,
}

/// Answers as the person types, so they know the code is right before filling in the rest.
pub async fn check_code(State(app): AppState, Form(form): Form<CodeForm>) -> Result {
    if is_claimed(&app).await? {
        return Ok(to_front_door(&app).await?.into_response());
    }
    render(CodeBadge {
        code_status: check(&app, &form.code),
    })
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct ClaimForm {
    code: String,
    name: String,
    username: String,
    password: String,
}

pub async fn claim(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Form(form): Form<ClaimForm>,
) -> Result {
    if is_claimed(&app).await? {
        return Ok(to_front_door(&app).await?.into_response());
    }
    let name = form.name.trim().to_owned();
    let username = form.username.trim().to_owned();
    let code_status = check(&app, &form.code);
    let problems = ClaimPage {
        csrf,
        code_status,
        code_problem: (code_status != CodeStatus::Matches)
            .then_some("That isn’t the code in the log. Restarting the server makes a new one."),
        name_problem: people::name_problem(&name),
        username_problem: people::username_problem(&username),
        password_problem: auth::password_problem(&form.password),
        code: form.code,
        name: name.clone(),
        username: username.clone(),
    };
    if problems.code_problem.is_some()
        || problems.name_problem.is_some()
        || problems.username_problem.is_some()
        || problems.password_problem.is_some()
    {
        return render_with_problems(problems);
    }
    let new = NewUser {
        name,
        username,
        password_hash: app.passwords.hash(form.password).await?,
    };
    let Some(token) = people::create_first_user(&app.db, &new).await? else {
        return Ok(Redirect::to("/sign-in").into_response());
    };
    let mut response = Redirect::to("/setup/server").into_response();
    set_session(&mut response, &token, is_https(&headers));
    Ok(response)
}

#[derive(Template)]
#[template(path = "server.html")]
struct ServerPage<'a> {
    csrf: String,
    me: User,
    step: u8,
    host: String,
    key: &'a str,
    database: String,
    backups: String,
    key_file: String,
}

pub async fn server_page(
    State(app): AppState,
    Extension(me): Me,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
) -> Result {
    if db::setting(&app.db, KEY_SHOWN).await?.is_some() {
        return Ok(Redirect::to("/").into_response());
    }
    render(ServerPage {
        csrf,
        me,
        step: 2,
        host: Address::of(&app.config, &headers).host,
        key: app.key.reveal(),
        database: app.config.database().display().to_string(),
        backups: app.config.backups().display().to_string(),
        key_file: app.config.key_file.display().to_string(),
    })
}

/// Moving on from the server screen is what makes this the only time the key is shown.
pub async fn server_done(State(app): AppState) -> Result {
    db::set_setting(&app.db, KEY_SHOWN, "yes").await?;
    Ok(Redirect::to("/setup/household").into_response())
}
