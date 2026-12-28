//! Routes, and the checks that every request passes through.
//!
//! Two rules hold for every route, including ones added later:
//! - Anything that isn't a plain read needs a CSRF token (`check_forms`).
//! - Everything in `private` needs a login (`require_login`).

mod account;
mod accounts;
mod address;
mod alerts;
mod assets;
mod calendar;
mod categories;
mod chart;
mod docs;
mod goals;
mod household;
mod import;
mod income;
mod pages;
mod plan;
mod recurring;
mod runway;
mod settings;
mod setup;
mod sign_in;
mod transactions;

use std::sync::Arc;

pub use assets::build;

use askama::Template;
use axum::{
    Extension, Router,
    body::{Body, to_bytes},
    extract::{DefaultBodyLimit, FromRequest, Multipart, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
};
use sqlx::SqlitePool;

use crate::{
    auth::{self, Passwords, Throttle, User},
    config::Config,
    db, files, household as people,
    key::Key,
    send::Alerter,
    simplefin::Client,
    sync::Syncer,
};

const SESSION_COOKIE: &str = "straightline_session";
/// Ties a form to a browser before anyone has signed in.
const VISITOR_COOKIE: &str = "straightline_visitor";
const MAX_FORM_BYTES: usize = 64 * 1024;
/// Set once the key has been shown, after which no screen shows it again.
const KEY_SHOWN: &str = "key_shown";

pub struct App {
    pub config: Config,
    pub db: SqlitePool,
    /// Present only while nobody has a login. A new one is made at each start.
    pub setup_code: Option<String>,
    pub syncer: Arc<Syncer>,
    pub alerter: Arc<Alerter>,
    key: Arc<Key>,
    passwords: Passwords,
    throttle: Throttle,
}

impl App {
    pub async fn new(config: Config, db: SqlitePool, key: Key) -> anyhow::Result<Arc<Self>> {
        Self::with_client(config, db, key, Client::default()).await
    }

    pub async fn with_client(
        config: Config,
        db: SqlitePool,
        key: Key,
        client: Client,
    ) -> anyhow::Result<Arc<Self>> {
        let key = Arc::new(key);
        // Sorts what came in before this version knew how.
        let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
        crate::categories::sort(&mut tx, None).await?;
        crate::transfers::find(&mut tx).await?;
        crate::recurring::refresh(&mut tx).await?;
        tx.commit().await?;
        let setup_code = (!people::has_users(&db).await?).then(auth::random_code);
        let home = config.public_url.clone();
        Ok(Arc::new(Self {
            config,
            syncer: Arc::new(Syncer::new(db.clone(), key.clone(), client)),
            alerter: Arc::new(Alerter::new(db.clone(), key.clone(), home)),
            db,
            setup_code,
            key,
            passwords: Passwords::new()?,
            throttle: Throttle::default(),
        }))
    }
}

type AppState = State<Arc<App>>;
type Result<T = Response> = std::result::Result<T, Failure>;

pub fn router(app: Arc<App>) -> Router {
    let private = Router::new()
        .route("/", get(pages::first))
        // The page with a summary, until it became a part of the plan.
        .route("/overview", get(pages::first))
        .route("/household", get(household::page))
        .route(
            "/household/{id}/remove",
            get(household::remove_page).post(household::remove),
        )
        .route("/household/invites", post(household::invite))
        .route("/household/invites/{id}/renew", post(household::renew))
        .route("/household/invites/{id}/cancel", post(household::cancel))
        .route(
            "/setup/server",
            get(setup::server_page).post(setup::server_done),
        )
        .route("/setup/household", get(household::setup_page))
        .route("/import", get(import::choose).post(import::upload))
        .route("/import/{id}", get(import::review).post(import::submit))
        .route("/import/{id}/cancel", post(import::cancel))
        .route("/accounts", get(accounts::page))
        .route("/accounts/new", get(account::new_page).post(account::add))
        .route(
            "/accounts/{id}",
            get(account::detail).post(accounts::change),
        )
        .route("/accounts/{id}/balance", post(account::enter_balance))
        .route(
            "/accounts/{id}/balance/{day}/delete",
            post(account::remove_balance),
        )
        .route("/accounts/{id}/rename", post(account::rename))
        .route(
            "/accounts/{id}/delete",
            get(account::delete_page).post(account::delete),
        )
        .route("/accounts/deleted/restore", post(account::allow_again))
        .route("/accounts/{id}/merge", post(accounts::merge))
        .route(
            "/connect",
            get(accounts::connect_page).post(accounts::connect),
        )
        .route("/connect/check", post(accounts::check_token))
        .route("/connections/{id}/sync", post(accounts::sync_now))
        .route("/connections/{id}/disconnect", post(accounts::disconnect))
        .route("/transactions", get(transactions::list))
        .route(
            "/transactions/{id}",
            get(transactions::detail).post(transactions::choose),
        )
        .route("/income", get(income::page))
        .route("/income/{id}/count", post(income::count))
        .route("/income/{id}/leave-out", post(income::leave_out))
        .route("/net-worth", get(accounts::moved))
        // Links in old alerts and bookmarks.
        .route("/subscriptions", get(recurring::moved))
        .route("/subscriptions/{id}", get(recurring::moved_one))
        .route("/recurring", get(recurring::page).post(recurring::add))
        .route("/recurring/new", get(recurring::new_page))
        .route("/recurring/confirm", post(recurring::confirm))
        .route("/recurring/seen", post(recurring::seen))
        .route(
            "/recurring/{id}",
            get(recurring::detail).post(recurring::edit),
        )
        .route("/recurring/{id}/track", post(recurring::track))
        .route("/recurring/{id}/remind", post(recurring::remind))
        .route("/recurring/{id}/cancel", post(recurring::cancel))
        .route("/recurring/{id}/delete", post(recurring::delete))
        .route("/calendar", get(calendar::page))
        .route("/calendar/link", post(calendar::renew))
        .route("/calendar/link/delete", post(calendar::turn_off))
        .route("/budget", get(plan::moved))
        .route("/plan", get(plan::page))
        .route("/plan/saving", post(plan::choose_saving))
        .route("/plan/goal/{id}", post(plan::choose_goal))
        .route("/plan/card/{id}", post(plan::choose_extra))
        .route("/plan/card/{id}/details", post(plan::save_details))
        .route("/goals", get(goals::page).post(goals::add))
        .route("/goals/new", get(goals::new_page))
        .route("/goals/{id}", get(goals::detail).post(goals::edit))
        .route("/goals/{id}/money", post(goals::put))
        .route(
            "/goals/{id}/money/{entry}/delete",
            post(goals::delete_entry),
        )
        .route("/goals/{id}/delete", post(goals::delete))
        .route("/alerts", get(alerts::page).post(alerts::save))
        .route("/alerts/new", get(alerts::new_page).post(alerts::add))
        .route("/alerts/{id}/test", post(alerts::test))
        .route("/alerts/{id}/delete", post(alerts::remove))
        .route("/settings", get(settings::page))
        .route(
            "/settings/you",
            get(settings::you_page).post(settings::save_you),
        )
        .route(
            "/settings/look",
            get(settings::look_page).post(settings::save_look),
        )
        .route("/settings/password", post(settings::change_password))
        .route("/settings/sign-out-others", post(settings::sign_out_others))
        .route("/settings/server", get(settings::server_page))
        .route("/settings/backup", post(settings::back_up))
        .route("/docs", get(docs::page))
        .route("/docs/{*path}", get(docs::one))
        .route("/more", get(pages::more))
        .route("/categories", get(categories::page).post(categories::add))
        .route("/categories/{id}/rename", post(categories::rename))
        .route("/categories/{id}/delete", post(categories::delete))
        .route("/rules", post(categories::add_rule))
        .route("/rules/{id}/delete", post(categories::delete_rule))
        .route("/sign-out", post(sign_in::sign_out))
        .layer(middleware::from_fn_with_state(app.clone(), require_login));

    let public = Router::new()
        .route("/setup", get(setup::claim_page).post(setup::claim))
        .route("/setup/check", post(setup::check_code))
        .route("/sign-in", get(sign_in::page).post(sign_in::sign_in))
        .route(
            "/join/{code}",
            get(household::join_page).post(household::join),
        );

    private
        .merge(public)
        .fallback(pages::not_found)
        .layer(middleware::from_fn(check_forms))
        // The form check has its own limits.
        .layer(DefaultBodyLimit::disable())
        // Outside the form check, so the health check and assets never get cookies.
        .route("/health", get(health))
        // Calendar apps can't sign in, so the address itself is the secret.
        .route("/feeds/{file}", get(calendar::feed))
        .route("/assets/{*path}", get(assets::serve))
        .layer(middleware::from_fn(secure_headers))
        .with_state(app)
}

async fn health(State(app): AppState) -> Result {
    sqlx::query("SELECT 1").execute(&app.db).await?;
    Ok("ok".into_response())
}

/// The token to put in every form, in a field named `csrf`.
#[derive(Clone)]
struct Csrf(String);

/// Gives each browser a secret cookie, and rejects changes that don't carry the matching token.
async fn check_forms(request: Request, next: Next) -> Response {
    let headers = request.headers();
    let known = cookie(headers, SESSION_COOKIE).or_else(|| cookie(headers, VISITOR_COOKIE));
    let https = is_https(headers);
    let is_new = known.is_none();
    let secret = known.unwrap_or_else(auth::random_token);
    let token = auth::csrf_token(&secret);

    let mut request = request;
    let is_form = !matches!(
        *request.method(),
        Method::GET | Method::HEAD | Method::OPTIONS
    );
    if is_form {
        let (parts, body) = request.into_parts();
        let limit = if parts.uri.path() == "/import" {
            files::MAX_BYTES + MAX_FORM_BYTES
        } else {
            MAX_FORM_BYTES
        };
        // Without a known browser there is no token to match, so don't read what it sends.
        if is_new {
            return pages::stale_form();
        }
        let Ok(body) = to_bytes(body, limit).await else {
            return pages::too_large();
        };
        let copy = Request::from_parts(parts.clone(), Body::from(body.clone()));
        let mut given = parts
            .headers
            .get("x-csrf-token")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
            .or_else(|| form_field(&body, "csrf"));
        if given.is_none() {
            given = upload_token(copy).await;
        }
        if !given.is_some_and(|g| auth::same(&g, &token)) {
            return pages::stale_form();
        }
        request = Request::from_parts(parts, Body::from(body));
    }
    request.extensions_mut().insert(Csrf(token));

    let mut response = next.run(request).await;
    // A page that answers a form directly has no address of its own. The script must know that.
    if is_form && !response.status().is_redirection() {
        let yes = HeaderValue::from_static("yes");
        response.headers_mut().insert("x-form-answer", yes);
    }
    if is_new {
        set_cookie(&mut response, VISITOR_COOKIE, &secret, None, https);
    }
    response
}

fn form_field(body: &[u8], name: &str) -> Option<String> {
    let fields: Vec<(String, String)> = serde_urlencoded::from_bytes(body).ok()?;
    fields.into_iter().find(|(k, _)| k == name).map(|(_, v)| v)
}

/// The token in a form that carries a file. It has to come before the file.
async fn upload_token(request: Request) -> Option<String> {
    let mut form = Multipart::from_request(request, &()).await.ok()?;
    let field = form.next_field().await.ok()??;
    if field.name() != Some("csrf") {
        return None;
    }
    field.text().await.ok()
}

/// Lets signed-in people through, and sends everyone else to setup or sign in.
async fn require_login(State(app): AppState, mut request: Request, next: Next) -> Result {
    let token = cookie(request.headers(), SESSION_COOKIE);
    let session = match &token {
        Some(token) => auth::find_session(&app.db, token).await?,
        None => None,
    };
    let (Some(token), Some(session)) = (token, session) else {
        return Ok(to_front_door(&app).await?.into_response());
    };
    // Until the key has been shown, setup isn't finished, so nothing else opens.
    let path = request.uri().path();
    if path != "/setup/server"
        && path != "/sign-out"
        && db::setting(&app.db, KEY_SHOWN).await?.is_none()
    {
        return Ok(Redirect::to("/setup/server").into_response());
    }
    let https = is_https(request.headers());
    request.extensions_mut().insert(session.user);
    let mut response = next.run(request).await;
    // Signing out sets this cookie itself.
    if session.renewed && !response.headers().contains_key(header::SET_COOKIE) {
        set_session(&mut response, &token, https);
    }
    Ok(response)
}

async fn to_front_door(app: &App) -> Result<Redirect> {
    let to = if people::has_users(&app.db).await? {
        "/sign-in"
    } else {
        "/setup"
    };
    Ok(Redirect::to(to))
}

/// Whoever is signed in, for public pages that only want to know.
async fn current_user(app: &App, headers: &HeaderMap) -> Result<Option<User>> {
    match cookie(headers, SESSION_COOKIE) {
        Some(token) => Ok(auth::find_session(&app.db, &token).await?.map(|s| s.user)),
        None => Ok(None),
    }
}

async fn secure_headers(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    for (name, value) in [
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; \
             font-src 'self'; connect-src 'self'; manifest-src 'self'; form-action 'self'; base-uri 'none'; \
             frame-ancestors 'none'",
        ),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::X_FRAME_OPTIONS, "DENY"),
        // Invite links are secrets, so they never leave in a Referer header.
        (header::REFERRER_POLICY, "no-referrer"),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    headers
        .entry(header::CACHE_CONTROL)
        .or_insert(HeaderValue::from_static("no-store"));
    response
}

/// HTTPS is up to the proxy in front, which says so in this header.
fn is_https(headers: &HeaderMap) -> bool {
    headers
        .get("x-forwarded-proto")
        .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"https"))
}

fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(n, v)| *n == name && !v.is_empty())
        .map(|(_, v)| v.to_owned())
}

/// `value` must be a token made here, or empty.
fn set_cookie(response: &mut Response, name: &str, value: &str, max_age: Option<i64>, https: bool) {
    let mut text = format!("{name}={value}; Path=/; HttpOnly; SameSite=Lax");
    if let Some(seconds) = max_age {
        text += &format!("; Max-Age={seconds}");
    }
    if https {
        text += "; Secure";
    }
    let value = HeaderValue::from_str(&text).expect("cookie values are plain ASCII");
    response.headers_mut().append(header::SET_COOKIE, value);
}

fn set_session(response: &mut Response, token: &str, https: bool) {
    let age = Some(auth::SESSION_SECONDS);
    set_cookie(response, SESSION_COOKIE, token, age, https);
}

fn render(template: impl Template) -> Result {
    Ok(Html(template.render()?).into_response())
}

/// The same page again, with messages about what to fix.
fn render_with_problems(template: impl Template) -> Result {
    Ok((StatusCode::UNPROCESSABLE_ENTITY, Html(template.render()?)).into_response())
}

/// An error the person can't fix. The details go to the log, never to the browser.
struct Failure(anyhow::Error);

impl<E: Into<anyhow::Error>> From<E> for Failure {
    fn from(error: E) -> Self {
        Self(error.into())
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        eprintln!("error: {:#}", self.0);
        pages::something_broke()
    }
}

type Me = Extension<User>;
type Token = Extension<Csrf>;

/// An amount that a person typed, such as "$1,200". Never negative.
fn typed_amount(text: &str, currency: crate::money::Currency) -> Option<crate::money::Money> {
    let text = text.trim().replace(['$', ','], "");
    let money = crate::money::Money::parse(&text, currency).ok()?;
    // More than anyone has, and small enough to add up safely.
    (0..=100_000_000_000_000)
        .contains(&money.minor)
        .then_some(money)
}
