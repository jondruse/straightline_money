//! What to hear about, and where.

use askama::Template;
use axum::{
    Extension, Form,
    extract::{Path, Query, State},
    http::HeaderMap,
    response::{IntoResponse, Redirect},
};
use serde::Deserialize;

use super::{
    App, AppState, Csrf, Result, Token,
    pages::{self, Shell, today},
    render, render_with_problems, typed_amount,
};
use crate::{
    accounts,
    alerts::{self, Alert, Settings},
    money::Money,
    send::{self, Destination, Details, Encryption},
    ui,
};

const PAGE: &str = "/alerts";
const LISTED: i64 = 20;

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Shown {
    /// The destination that a test just went to.
    tested: Option<i64>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct SettingsForm {
    over_budget: Option<String>,
    large: Option<String>,
    large_from: String,
    bills: Option<String>,
    bills_days: String,
    changes: Option<String>,
}

#[derive(Template)]
#[template(path = "alerts.html")]
struct Page {
    shell: Shell,
    settings: Settings,
    large_from: String,
    bills_days: String,
    large_problem: Option<&'static str>,
    days_problem: Option<&'static str>,
    places: Vec<Destination>,
    tested: Option<i64>,
    recent: Vec<Alert>,
    /// The time here, because servers are often set to another time zone.
    time: String,
}

impl Page {
    fn was_tested(&self, id: impl std::borrow::Borrow<i64>) -> bool {
        self.tested == Some(*id.borrow())
    }
}

async fn show(app: &App, headers: &HeaderMap, csrf: String, tested: Option<i64>) -> Result<Page> {
    let settings = alerts::settings(&app.db).await?;
    let currency = accounts::main_currency(&app.db).await?;
    Ok(Page {
        shell: Shell::load(app, headers, csrf).await?,
        large_from: ui::plain(Money::new(settings.large_from, currency)),
        bills_days: settings.bills_days.to_string(),
        settings,
        large_problem: None,
        days_problem: None,
        places: send::destinations(&app.db).await?,
        tested,
        recent: alerts::recent(&app.db, LISTED).await?,
        time: jiff::ZonedDateTime::now().strftime("%-I:%M %p").to_string(),
    })
}

pub async fn page(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Query(shown): Query<Shown>,
) -> Result {
    render(show(&app, &headers, csrf, shown.tested).await?)
}

pub async fn save(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Form(form): Form<SettingsForm>,
) -> Result {
    let currency = accounts::main_currency(&app.db).await?;
    let from = typed_amount(&form.large_from, currency).filter(|m| m.minor > 0);
    let days = form.bills_days.trim().parse().ok();
    let days = days.filter(|d| (0..=30).contains(d));
    let settings = Settings {
        over_budget: form.over_budget.is_some(),
        large: form.large.is_some(),
        large_from: from.map_or(1, |m| m.minor),
        bills: form.bills.is_some(),
        bills_days: days.unwrap_or(0),
        changes: form.changes.is_some(),
    };
    if from.is_some() && days.is_some() {
        app.alerter.change(&settings, today()).await?;
        return Ok(Redirect::to(PAGE).into_response());
    }
    let page = show(&app, &headers, csrf, None).await?;
    render_with_problems(Page {
        settings,
        large_from: form.large_from,
        bills_days: form.bills_days,
        large_problem: from.is_none().then_some("Enter an amount, such as 500."),
        days_problem: days.is_none().then_some("Enter a number from 0 to 30."),
        ..page
    })
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Fields {
    kind: String,
    url: String,
    token: String,
    to: String,
    from: String,
    host: String,
    port: String,
    encryption: String,
    username: String,
    password: String,
}

#[derive(Default)]
struct Problems {
    url: Option<&'static str>,
    to: Option<&'static str>,
    from: Option<&'static str>,
    host: Option<&'static str>,
    port: Option<&'static str>,
    username: Option<&'static str>,
    /// Passwords and tokens can be anything.
    secret: Option<&'static str>,
}

#[derive(Template)]
#[template(path = "alert_new.html")]
struct NewPage {
    shell: Shell,
    fields: Fields,
    problems: Problems,
}

impl NewPage {
    fn kinds(&self) -> [(&'static str, &'static str); 3] {
        [("email", "Email"), ("ntfy", "ntfy"), ("webhook", "Webhook")]
    }
}

pub async fn new_page(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Query(asked): Query<Fields>,
) -> Result {
    // Only the kind, so that a link can't fill in anything else.
    let kind = match asked.kind.as_str() {
        "ntfy" | "webhook" => asked.kind,
        _ => "email".into(),
    };
    render(NewPage {
        shell: Shell::load(&app, &headers, csrf).await?,
        fields: Fields {
            kind,
            port: "587".into(),
            ..Default::default()
        },
        problems: Problems::default(),
    })
}

fn read(fields: &Fields) -> std::result::Result<Details, Problems> {
    match fields.kind.as_str() {
        "ntfy" => match send::read_topic(&fields.url) {
            Some((server, topic)) => Ok(Details::Ntfy {
                server,
                topic,
                token: fields.token.trim().to_owned(),
            }),
            None => Err(Problems {
                url: Some("Enter the topic’s whole address, such as https://ntfy.sh/your-topic."),
                ..Default::default()
            }),
        },
        "webhook" => match send::read_url(&fields.url) {
            Some(url) => Ok(Details::Webhook { url: url.into() }),
            None => Err(Problems {
                url: Some("Enter a whole address that starts with https:// or http://."),
                ..Default::default()
            }),
        },
        _ => read_email(fields),
    }
}

fn read_email(fields: &Fields) -> std::result::Result<Details, Problems> {
    const NOT_EMAIL: &str = "Enter a whole email address.";
    let to: Vec<String> = fields
        .to
        .split([',', ';', ' '])
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
        .collect();
    let from = fields.from.trim();
    let host = fields.host.trim();
    let is_host = !host.is_empty()
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-:_".contains(&b));
    let port = fields.port.trim().parse::<u16>().ok().filter(|p| *p > 0);
    let encryption = Encryption::from_name(&fields.encryption).unwrap_or(Encryption::Starttls);
    let username = fields.username.trim();
    let is_exposed = encryption == Encryption::None && !username.is_empty();
    let is_fine = !to.is_empty() && to.len() <= 10 && to.iter().all(|t| send::is_email(t));
    match port {
        Some(port) if is_fine && send::is_email(from) && is_host && !is_exposed => {
            Ok(Details::Email {
                host: host.to_owned(),
                port,
                encryption,
                username: username.to_owned(),
                password: fields.password.clone(),
                from: from.to_owned(),
                to,
            })
        }
        _ => Err(Problems {
            to: (!is_fine).then_some(NOT_EMAIL),
            from: (!send::is_email(from)).then_some(NOT_EMAIL),
            host: (!is_host).then_some("Enter the server’s name, such as smtp.example.com."),
            port: port.is_none().then_some("Enter a port, such as 587."),
            username: is_exposed.then_some("Choose an encryption, or leave this empty."),
            ..Default::default()
        }),
    }
}

pub async fn add(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Form(mut fields): Form<Fields>,
) -> Result {
    match read(&fields) {
        Ok(details) => {
            let id = app.alerter.add(&details, today()).await?;
            app.alerter.test(id).await?;
            Ok(Redirect::to(&format!("{PAGE}?tested={id}")).into_response())
        }
        Err(problems) => {
            // Passwords never go back into a page.
            fields.password.clear();
            fields.token.clear();
            render_with_problems(NewPage {
                shell: Shell::load(&app, &headers, csrf).await?,
                fields,
                problems,
            })
        }
    }
}

pub async fn test(State(app): AppState, Path(id): Path<i64>) -> Result {
    if app.alerter.test(id).await?.is_none() {
        return Ok(pages::not_found().await);
    }
    Ok(Redirect::to(&format!("{PAGE}?tested={id}")).into_response())
}

pub async fn remove(State(app): AppState, Path(id): Path<i64>) -> Result {
    send::remove(&app.db, id).await?;
    Ok(Redirect::to(PAGE).into_response())
}
