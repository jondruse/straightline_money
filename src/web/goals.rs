//! Savings goals.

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
    accounts::{self, Kind, Listed},
    goals::{self, Details, Entry, Goal, Status},
    ui,
};

const PAGE: &str = "/goals";

#[derive(Template)]
#[template(path = "goals.html")]
struct Goals {
    shell: Shell,
    today: Date,
    goals: Vec<Goal>,
}

pub async fn page(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
) -> Result {
    render(Goals {
        shell: Shell::load(&app, &headers, csrf).await?,
        today: today(),
        goals: goals::load(&app.db, today()).await?,
    })
}

/// The form as it was typed.
#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Fields {
    name: String,
    target: String,
    by: String,
    account: String,
    /// Only for a new goal.
    saved: String,
}

#[derive(Default)]
struct Problems {
    name: Option<&'static str>,
    target: Option<&'static str>,
    by: Option<&'static str>,
    account: Option<&'static str>,
    saved: Option<&'static str>,
    money: Option<&'static str>,
}

impl Problems {
    fn any(&self) -> bool {
        let all = [
            self.name,
            self.target,
            self.by,
            self.account,
            self.saved,
            self.money,
        ];
        all.iter().any(Option::is_some)
    }
}

#[derive(Template)]
#[template(path = "goal.html")]
struct Detail {
    shell: Shell,
    today: Date,
    goal: Option<Goal>,
    entries: Vec<Entry>,
    accounts: Vec<Listed>,
    fields: Fields,
    /// What was typed for money to add or take out.
    amount: String,
    problems: Problems,
}

/// Accounts that can hold savings.
async fn can_hold(app: &App) -> anyhow::Result<Vec<Listed>> {
    let mut all = accounts::list(&app.db).await?;
    all.retain(|a| matches!(a.kind, Kind::Savings | Kind::Checking | Kind::Other));
    // Savings accounts are what people are looking for.
    all.sort_by_key(|a| a.kind != Kind::Savings);
    Ok(all)
}

async fn show(
    app: &App,
    headers: &HeaderMap,
    csrf: String,
    id: Option<i64>,
    typed: Option<Fields>,
    amount: String,
    problems: Problems,
) -> Result {
    let all = goals::load(&app.db, today()).await?;
    let goal = all.into_iter().find(|g| Some(g.id) == id);
    if id.is_some() && goal.is_none() {
        return Ok(pages::not_found().await);
    }
    let fields = typed.unwrap_or_else(|| match &goal {
        None => Fields::default(),
        Some(goal) => Fields {
            name: goal.name.clone(),
            target: ui::plain(goal.money(goal.target)),
            by: goal.by_day.map(|d| d.to_string()).unwrap_or_default(),
            account: goal
                .account
                .as_ref()
                .map(|a| a.0.to_string())
                .unwrap_or_default(),
            saved: String::new(),
        },
    });
    let entries = match &goal {
        Some(goal) if goal.account.is_none() => goals::entries(&app.db, goal.id).await?,
        _ => Vec::new(),
    };
    let has_problems = problems.any();
    let page = Detail {
        shell: Shell::load(app, headers, csrf).await?,
        today: today(),
        goal,
        entries,
        accounts: can_hold(app).await?,
        fields,
        amount,
        problems,
    };
    if has_problems {
        render_with_problems(page)
    } else {
        render(page)
    }
}

pub async fn new_page(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
) -> Result {
    let none = Problems::default();
    show(&app, &headers, csrf, None, None, String::new(), none).await
}

pub async fn detail(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result {
    let none = Problems::default();
    show(&app, &headers, csrf, Some(id), None, String::new(), none).await
}

pub async fn add(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Form(fields): Form<Fields>,
) -> Result {
    save(&app, &headers, csrf, None, fields).await
}

pub async fn edit(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Form(fields): Form<Fields>,
) -> Result {
    save(&app, &headers, csrf, Some(id), fields).await
}

async fn save(
    app: &App,
    headers: &HeaderMap,
    csrf: String,
    id: Option<i64>,
    fields: Fields,
) -> Result {
    let known = goals::load(&app.db, today()).await?;
    let before = known.iter().find(|g| Some(g.id) == id);
    if id.is_some() && before.is_none() {
        return Ok(pages::not_found().await);
    }
    let mut problems = Problems::default();
    let name = fields.name.trim();
    if name.is_empty() || name.chars().count() > 60 {
        problems.name = Some("Enter a name of up to 60 characters.");
    }
    let accounts = can_hold(app).await?;
    let account = accounts
        .iter()
        .find(|a| Some(a.id) == fields.account.parse().ok());
    let currency = match (account, before) {
        (Some(account), _) => account.currency,
        (None, Some(goal)) => goal.currency,
        (None, None) => accounts::main_currency(&app.db).await?,
    };
    let target = typed_amount(&fields.target, currency).filter(|m| m.minor > 0);
    if target.is_none() {
        problems.target = Some("Enter how much you want to save, such as 5000.");
    }
    let by = fields.by.trim();
    let by_day: Option<Date> = by.parse().ok();
    let is_same = before.is_some_and(|g| g.by_day == by_day);
    let is_far = |d: Date| d.year() > today().year() + 50;
    if !by.is_empty() && !is_same && by_day.is_none_or(|d| d <= today() || is_far(d)) {
        problems.by = Some("Enter a day in the future, such as 2030-06-30.");
    }
    let mut saved = 0;
    if id.is_none() && account.is_none() && !fields.saved.trim().is_empty() {
        match typed_amount(&fields.saved, currency) {
            Some(money) => saved = money.minor,
            None => problems.saved = Some("Enter an amount, such as 250."),
        }
    }
    if let (Some(target), false) = (target, problems.any()) {
        let details = Details {
            name: name.to_owned(),
            target,
            by_day,
            account_id: account.map(|a| a.id),
        };
        if let Some(id) = goals::save(&app.db, id, &details).await? {
            if saved > 0 {
                goals::add_money(&app.db, id, today(), saved).await?;
            }
            return Ok(Redirect::to(&format!("{PAGE}/{id}")).into_response());
        }
        problems.account = Some("Another goal uses this account. Pick a different one.");
    }
    show(
        app,
        headers,
        csrf,
        id,
        Some(fields),
        String::new(),
        problems,
    )
    .await
}

#[derive(Deserialize)]
pub struct Put {
    amount: String,
    /// "in" or "out".
    way: String,
}

pub async fn put(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Form(form): Form<Put>,
) -> Result {
    let known = goals::load(&app.db, today()).await?;
    let Some(goal) = known.iter().find(|g| g.id == id) else {
        return Ok(pages::not_found().await);
    };
    let amount = typed_amount(&form.amount, goal.currency).filter(|m| m.minor > 0);
    let problem = match amount {
        None => "Enter an amount, such as 250.",
        Some(money) => {
            let minor = if form.way == "out" {
                -money.minor
            } else {
                money.minor
            };
            if goals::add_money(&app.db, id, today(), minor).await? {
                return Ok(Redirect::to(&format!("{PAGE}/{id}")).into_response());
            }
            "There isn’t that much in it."
        }
    };
    let problems = Problems {
        money: Some(problem),
        ..Default::default()
    };
    show(&app, &headers, csrf, Some(id), None, form.amount, problems).await
}

pub async fn delete_entry(State(app): AppState, Path((id, entry)): Path<(i64, i64)>) -> Result {
    goals::delete_entry(&app.db, id, entry).await?;
    Ok(Redirect::to(&format!("{PAGE}/{id}")).into_response())
}

pub async fn delete(State(app): AppState, Path(id): Path<i64>) -> Result {
    goals::delete(&app.db, id).await?;
    Ok(Redirect::to(PAGE).into_response())
}
