use askama::Template;
use axum::{
    Extension, Form,
    extract::State,
    http::HeaderMap,
    response::{IntoResponse, Redirect},
};
use serde::Deserialize;

use super::{
    AppState, Csrf, Result, SESSION_COOKIE, Token, cookie, current_user, is_https, render,
    render_with_problems, set_cookie, set_session, to_front_door,
};
use crate::{auth, household as people};

#[derive(Template)]
#[template(path = "sign_in.html")]
struct SignInPage {
    csrf: String,
    username: String,
    problem: Option<String>,
}

pub async fn page(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
) -> Result {
    if !people::has_users(&app.db).await? {
        return Ok(to_front_door(&app).await?.into_response());
    }
    if current_user(&app, &headers).await?.is_some() {
        return Ok(Redirect::to("/").into_response());
    }
    render(SignInPage {
        csrf,
        username: String::new(),
        problem: None,
    })
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct SignInForm {
    username: String,
    password: String,
}

pub async fn sign_in(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Form(form): Form<SignInForm>,
) -> Result {
    let username = form.username.trim().to_owned();
    let again = |problem: String| {
        render_with_problems(SignInPage {
            csrf,
            username: username.clone(),
            problem: Some(problem),
        })
    };
    // Nobody can have a name or password this long, so don't spend time on them.
    let possible = username.len() <= 32 && form.password.chars().count() <= auth::MAX_PASSWORD;
    if !possible {
        return again(WRONG.to_owned());
    }
    if let Err(seconds) = app.throttle.start(&username) {
        return again(format!(
            "Too many wrong passwords. Try again in {seconds} seconds."
        ));
    }
    let row: Option<(i64, String)> =
        sqlx::query_as("SELECT id, password_hash FROM users WHERE username = ?")
            .bind(&username)
            .fetch_optional(&app.db)
            .await?;
    let (id, hash) = row.unzip();
    let matches = app.passwords.matches(form.password, hash).await?;
    let (Some(id), true) = (id, matches) else {
        return again(WRONG.to_owned());
    };
    app.throttle.succeed(&username);
    if let Some(old) = cookie(&headers, SESSION_COOKIE) {
        auth::end_session(&app.db, &old).await?;
    }
    let token = auth::start_session(&app.db, id).await?;
    let mut response = Redirect::to("/").into_response();
    set_session(&mut response, &token, is_https(&headers));
    Ok(response)
}

/// One message for both cases, so it doesn't say which usernames exist.
const WRONG: &str = "That username and password don’t match.";

pub async fn sign_out(State(app): AppState, headers: HeaderMap) -> Result {
    if let Some(token) = cookie(&headers, SESSION_COOKIE) {
        auth::end_session(&app.db, &token).await?;
    }
    let mut response = Redirect::to("/sign-in").into_response();
    set_cookie(
        &mut response,
        SESSION_COOKIE,
        "",
        Some(0),
        is_https(&headers),
    );
    Ok(response)
}
