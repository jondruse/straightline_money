//! One account: its name and balances, and adding one by hand.

use askama::Template;
use axum::{
    Extension, Form,
    extract::{Path, State},
    http::HeaderMap,
    response::{IntoResponse, Redirect},
};
use jiff::civil::Date;
use serde::Deserialize;

use super::{
    App, AppState, Csrf, Result, Token,
    pages::{self, Shell, today},
    render, render_with_problems, typed_amount,
};
use crate::{
    accounts::{self, Kind, Listed, NewAccount},
    money::{Currency, Money},
    worth,
};

const PAGE: &str = "/accounts";

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Fields {
    name: String,
    kind: String,
    balance: String,
    day: String,
    /// Where the form was, if that's not the account's page.
    back: String,
}

#[derive(Default)]
struct Problems {
    name: Option<&'static str>,
    balance: Option<&'static str>,
    day: Option<&'static str>,
}

impl Problems {
    fn any(&self) -> bool {
        self.name.is_some() || self.balance.is_some() || self.day.is_some()
    }
}

#[derive(Template)]
#[template(path = "account.html")]
struct Page {
    shell: Shell,
    account: Option<Listed>,
    on_file: Vec<(Date, Money)>,
    fields: Fields,
    problems: Problems,
}

/// How many balances the page lists.
const LISTED: usize = 12;

async fn show(
    app: &App,
    headers: &HeaderMap,
    csrf: String,
    id: Option<i64>,
    typed: Option<Fields>,
    problems: Problems,
) -> Result {
    let account = match id {
        None => None,
        Some(id) => match find(app, id).await? {
            Some(account) => Some(account),
            None => return Ok(pages::not_found().await),
        },
    };
    let mut fields = typed.unwrap_or_default();
    if fields.kind.is_empty() {
        fields.kind = Kind::Property.name().into();
    }
    if let Some(account) = &account {
        // Each form on the page sends only its own fields.
        if fields.name.is_empty() && problems.name.is_none() {
            fields.name.clone_from(&account.name);
        }
        if fields.day.is_empty() {
            fields.day = today().to_string();
        }
    }
    let held = worth::load(&app.db).await?;
    let mut on_file = held
        .iter()
        .find(|a| Some(a.id) == id)
        .map(worth::Account::on_file)
        .unwrap_or_default();
    on_file.truncate(LISTED);
    let has_problems = problems.any();
    let page = Page {
        shell: Shell::load(app, headers, csrf).await?,
        account,
        on_file,
        fields,
        problems,
    };
    if has_problems {
        render_with_problems(page)
    } else {
        render(page)
    }
}

async fn find(app: &App, id: i64) -> anyhow::Result<Option<Listed>> {
    let all = accounts::list_all(&app.db).await?;
    Ok(all.into_iter().find(|a| a.id == id))
}

/// A balance that a person typed. What they owe is negative, unless they say it isn't.
fn typed_balance(text: &str, kind: Kind, currency: Currency) -> Option<Money> {
    let text = text.trim().replace('−', "-");
    let (is_minus, text) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.as_str()),
    };
    let mut money = typed_amount(text, currency)?;
    if is_minus != kind.is_debt() {
        money.minor = -money.minor;
    }
    Some(money)
}

fn typed_name(text: &str) -> Option<&str> {
    let name = text.trim();
    (!name.is_empty() && name.chars().count() <= 60).then_some(name)
}

const NO_NAME: &str = "Enter a name of up to 60 characters.";
const NO_BALANCE: &str = "Enter an amount, such as 1250.40.";

pub async fn new_page(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
) -> Result {
    show(&app, &headers, csrf, None, None, Problems::default()).await
}

pub async fn add(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Form(fields): Form<Fields>,
) -> Result {
    let Some(kind) = Kind::from_name(&fields.kind) else {
        return Ok(pages::stale_form());
    };
    let currency = accounts::main_currency(&app.db).await?;
    let name = typed_name(&fields.name);
    let balance = typed_balance(&fields.balance, kind, currency);
    if let (Some(name), Some(balance)) = (name, balance) {
        let new = NewAccount {
            name,
            institution: None,
            kind,
            currency,
            provider: None,
        };
        let mut tx = app.db.begin_with("BEGIN IMMEDIATE").await?;
        let id = accounts::add(&mut tx, &new).await?;
        accounts::set_balance(&mut tx, id, today(), balance).await?;
        tx.commit().await?;
        return Ok(Redirect::to(PAGE).into_response());
    }
    let problems = Problems {
        name: name.is_none().then_some(NO_NAME),
        balance: balance.is_none().then_some(NO_BALANCE),
        day: None,
    };
    show(&app, &headers, csrf, None, Some(fields), problems).await
}

pub async fn detail(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result {
    show(&app, &headers, csrf, Some(id), None, Problems::default()).await
}

pub async fn enter_balance(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Form(fields): Form<Fields>,
) -> Result {
    let Some(account) = find(&app, id).await? else {
        return Ok(pages::not_found().await);
    };
    let balance = typed_balance(&fields.balance, account.kind, account.currency);
    let day: Option<Date> = fields.day.trim().parse().ok();
    let day = day.filter(|d| d.year() >= 1970 && *d <= today());
    if let (Some(balance), Some(day)) = (balance, day) {
        if !accounts::enter_balance(&app.db, id, day, balance).await? {
            return Ok(pages::stale_form());
        }
        let next = match fields.back.as_str() {
            "home" => "/".into(),
            _ => format!("{PAGE}/{id}"),
        };
        return Ok(Redirect::to(&next).into_response());
    }
    let problems = Problems {
        name: None,
        balance: balance.is_none().then_some(NO_BALANCE),
        day: day.is_none().then_some("Enter today or an earlier day."),
    };
    show(&app, &headers, csrf, Some(id), Some(fields), problems).await
}

pub async fn remove_balance(State(app): AppState, Path((id, day)): Path<(i64, String)>) -> Result {
    let Ok(day) = day.parse() else {
        return Ok(pages::stale_form());
    };
    accounts::remove_balance(&app.db, id, day).await?;
    Ok(Redirect::to(&format!("{PAGE}/{id}")).into_response())
}

pub async fn rename(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Form(fields): Form<Fields>,
) -> Result {
    if let Some(name) = typed_name(&fields.name) {
        accounts::rename(&app.db, id, name).await?;
        return Ok(Redirect::to(&format!("{PAGE}/{id}")).into_response());
    }
    let problems = Problems {
        name: Some(NO_NAME),
        ..Default::default()
    };
    show(&app, &headers, csrf, Some(id), Some(fields), problems).await
}

pub async fn delete(State(app): AppState, Path(id): Path<i64>) -> Result {
    if !accounts::delete(&app.db, id).await? {
        return Ok(pages::stale_form());
    }
    Ok(Redirect::to(PAGE).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_people_owe_is_negative() {
        let read = |text, kind| typed_balance(text, kind, Currency::USD).map(|m| m.minor);
        assert_eq!(read("$1,284.60", Kind::CreditCard), Some(-128_460));
        assert_eq!(read("-20", Kind::CreditCard), Some(2_000));
        assert_eq!(read("−20.5", Kind::Checking), Some(-2_050));
        assert_eq!(read("390,000", Kind::Property), Some(39_000_000));
        for bad in ["", "-", "--5", "abc", "1.234", "99999999999999999"] {
            assert_eq!(read(bad, Kind::Checking), None, "{bad}");
        }
    }
}
