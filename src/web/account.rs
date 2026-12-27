//! One account: its name and balances, and adding one by hand.

use askama::Template;
use axum::{
    Extension, Form,
    extract::{Path, Query, State},
    http::HeaderMap,
    response::{IntoResponse, Redirect, Response},
};
use jiff::civil::Date;
use serde::Deserialize;

use super::{
    App, AppState, Csrf, Result, Token,
    accounts::{self as accounts_page, Field, News, Trouble},
    pages::{self, Shell, today},
    render, render_with_problems, typed_amount,
};
use crate::{
    accounts::{self, Contents, Kind, Listed, NewAccount},
    money::{Currency, Money},
    recurring, ui, worth,
};

const PAGE: &str = "/accounts";

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Fields {
    name: String,
    kind: String,
    balance: String,
    day: String,
    /// Not empty if the form is in the list of accounts, which people go back to then.
    stay: String,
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

/// To the list of accounts, or to the page of this one.
fn back(id: i64, stays: bool) -> Response {
    if stays {
        return accounts_page::back_to(id);
    }
    Redirect::to(&format!("{PAGE}/{id}")).into_response()
}

fn typed_name(text: &str) -> Option<&str> {
    let name = text.trim();
    (!name.is_empty() && name.chars().count() <= 60).then_some(name)
}

const NO_NAME: &str = "Enter a name of up to 60 characters.";
const NO_BALANCE: &str = "Enter an amount, such as 1250.40.";

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Start {
    kind: String,
}

pub async fn new_page(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Query(start): Query<Start>,
) -> Result {
    let fields = Fields {
        kind: start.kind,
        ..Default::default()
    };
    let problems = Problems::default();
    show(&app, &headers, csrf, None, Some(fields), problems).await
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
        recurring::refresh(&mut tx).await?;
        tx.commit().await?;
        // The plan has more to ask about a loan, such as which payment is for it.
        let to = if kind.is_loan() {
            format!("/plan?edit={id}#card-{id}-part")
        } else {
            PAGE.into()
        };
        return Ok(Redirect::to(&to).into_response());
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
    let stays = !fields.stay.is_empty();
    let day: Option<Date> = if stays {
        Some(today())
    } else {
        fields.day.trim().parse().ok()
    };
    let day = day.filter(|d| d.year() >= 1970 && *d <= today());
    if let (Some(balance), Some(day)) = (balance, day) {
        if !accounts::enter_balance(&app.db, id, day, balance).await? {
            return Ok(pages::stale_form());
        }
        return Ok(back(id, stays));
    }
    if stays {
        let trouble = Trouble {
            account: id,
            field: Field::Balance,
            typed: fields.balance,
            words: NO_BALANCE,
        };
        return accounts_page::show(&app, &headers, csrf, News::default(), Some(trouble)).await;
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
    let stays = !fields.stay.is_empty();
    if let Some(name) = typed_name(&fields.name) {
        accounts::rename(&app.db, id, name).await?;
        return Ok(back(id, stays));
    }
    if stays {
        let trouble = Trouble {
            account: id,
            field: Field::Name,
            typed: fields.name,
            words: NO_NAME,
        };
        return accounts_page::show(&app, &headers, csrf, News::default(), Some(trouble)).await;
    }
    let problems = Problems {
        name: Some(NO_NAME),
        ..Default::default()
    };
    show(&app, &headers, csrf, Some(id), Some(fields), problems).await
}

#[derive(Template)]
#[template(path = "account_delete.html")]
struct DeletePage {
    shell: Shell,
    a: Listed,
    c: Contents,
}

impl DeletePage {
    /// What else goes away.
    fn goes(&self) -> Vec<String> {
        let c = &self.c;
        let mut all = Vec::new();
        if c.transactions > 0 {
            let count = ui::counted(c.transactions, "transaction");
            all.push(format!("{count}, with the categories you chose"));
        }
        if c.balances > 0 {
            let count = ui::counted(c.balances, "balance");
            all.push(format!(
                "{count}, so your net worth changes for earlier days too"
            ));
        }
        if !c.recurring.is_empty() {
            let count = ui::counted(c.recurring.len(), "recurring payment");
            let names = c.recurring.join(", ");
            all.push(format!("{count} that only this account pays: {names}"));
        }
        if self.a.kind.is_debt() {
            all.push("Its section in the plan, with the amounts you chose".into());
        }
        if !c.goals.is_empty() {
            all.push(format!(
                "What you saved for {}. The goal stays, but it no longer counts this account.",
                c.goals.join(", ")
            ));
        }
        if !c.loans.is_empty() {
            all.push(format!("The property value of {}", c.loans.join(", ")));
        }
        all
    }
}

/// Says what goes away, before anything does.
pub async fn delete_page(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result {
    let Some(account) = find(&app, id).await? else {
        return Ok(pages::not_found().await);
    };
    render(DeletePage {
        shell: Shell::load(&app, &headers, csrf).await?,
        a: account,
        c: accounts::contents(&app.db, id).await?,
    })
}

#[derive(Deserialize)]
pub struct Sure {
    /// Only the page that says what goes away sends this.
    sure: Option<String>,
}

pub async fn delete(State(app): AppState, Path(id): Path<i64>, Form(form): Form<Sure>) -> Result {
    if form.sure.is_none() || !accounts::delete(&app.db, id).await? {
        return Ok(pages::stale_form());
    }
    Ok(Redirect::to(PAGE).into_response())
}

#[derive(Deserialize)]
pub struct Again {
    id: String,
}

/// Lets the next sync bring a deleted account back.
pub async fn allow_again(State(app): AppState, Form(form): Form<Again>) -> Result {
    accounts::allow_again(&app.db, &form.id).await?;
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
