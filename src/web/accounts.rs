//! The accounts page, and connecting banks.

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
    pages::{self, Shell},
    render, render_with_problems,
};
use crate::{
    accounts::{self, Kind, Listed},
    money::Money,
    sync::{self, Outcome, Problem, Status},
};

const PAGE: &str = "/accounts";
const SIMPLEFIN: &str = "https://bridge.simplefin.org";

/// Accounts of similar kinds, with their total.
struct Group {
    name: &'static str,
    total: Option<Money>,
    accounts: Vec<Listed>,
}

const GROUPS: [(&str, &[Kind]); 5] = [
    ("Cash", &[Kind::Checking, Kind::Savings]),
    ("Credit cards", &[Kind::CreditCard]),
    ("Loans", &[Kind::Loan, Kind::Mortgage]),
    ("Property", &[Kind::Property]),
    ("Other", &[Kind::Other]),
];

/// One color in a bar, in thousandths of its width.
struct Slice {
    name: &'static str,
    color: usize,
    amount: Money,
    start: i64,
    width: i64,
}

struct Side {
    label: &'static str,
    total: Money,
    slices: Vec<Slice>,
}

struct Worth {
    net: Money,
    sides: Vec<Side>,
    /// Accounts in other currencies, which can't be added up with the rest.
    left_out: usize,
}

fn groups(all: Vec<Listed>) -> Vec<Group> {
    let mut groups: Vec<Group> = GROUPS
        .iter()
        .map(|(name, _)| Group {
            name,
            total: None,
            accounts: Vec::new(),
        })
        .collect();
    for account in all {
        let place = GROUPS.iter().position(|(_, k)| k.contains(&account.kind));
        groups[place.unwrap_or(GROUPS.len() - 1)]
            .accounts
            .push(account);
    }
    for group in &mut groups {
        let counted = group.accounts.iter().filter(|a| a.tracked);
        let mut amounts = counted.filter_map(|a| a.balance);
        // Accounts in different currencies have no total.
        group.total = amounts
            .next()
            .and_then(|first| amounts.try_fold(first, |sum, b| sum.checked_add(b).ok()));
    }
    groups.retain(|g| !g.accounts.is_empty());
    groups
}

fn worth(groups: &[Group]) -> Option<Worth> {
    let all = || {
        let tracked = groups
            .iter()
            .flat_map(|g| &g.accounts)
            .filter(|a| a.tracked);
        tracked.filter_map(|a| a.balance)
    };
    let currency = all().next()?.currency;
    let sum = |minors: &mut dyn Iterator<Item = i64>| {
        Money::new(minors.fold(0, i64::saturating_add), currency)
    };
    let sides = [("You own", true), ("You owe", false)].map(|(label, own)| {
        let mut parts: Vec<(usize, &'static str, Money)> = groups
            .iter()
            .enumerate()
            .map(|(i, g)| {
                let tracked = g.accounts.iter().filter(|a| a.tracked);
                let mut minors = tracked
                    .filter_map(|a| a.balance)
                    .filter(|b| b.currency == currency && (b.minor > 0) == own)
                    .map(|b| b.minor.saturating_abs());
                (i, g.name, sum(&mut minors))
            })
            .filter(|(_, _, m)| m.minor > 0)
            .collect();
        parts.sort_by_key(|(_, _, m)| -m.minor);
        let total = sum(&mut parts.iter().map(|p| p.2.minor));
        let mut start = 0;
        let slices = parts
            .into_iter()
            .map(|(_, name, amount)| {
                let share = i128::from(amount.minor) * 1000 / i128::from(total.minor);
                let width = i64::try_from(share).unwrap_or(1000).max(12);
                let slice = Slice {
                    name,
                    color: GROUPS.iter().position(|g| g.0 == name).unwrap_or(0),
                    amount,
                    start,
                    width: (width - 6).min(1000 - start).max(0),
                };
                start += width;
                slice
            })
            .collect();
        Side {
            label,
            total,
            slices,
        }
    });
    Some(Worth {
        net: sum(&mut all().filter(|b| b.currency == currency).map(|b| b.minor)),
        left_out: all().filter(|b| b.currency != currency).count(),
        sides: sides.into_iter().filter(|s| s.total.minor > 0).collect(),
    })
}

#[derive(Template)]
#[template(path = "accounts.html")]
struct AccountsPage {
    shell: Shell,
    groups: Vec<Group>,
    worth: Option<Worth>,
    connections: Vec<Status>,
    /// Accounts from files that a synced one could be the same as.
    from_files: Vec<(i64, String)>,
    key_file: String,
    news: News,
    simplefin: &'static str,
}

/// What just happened, for a message at the top.
#[derive(Deserialize, Default)]
#[serde(default)]
pub struct News {
    /// How many accounts a new connection brought.
    found: Option<usize>,
    checked: Option<String>,
}

pub async fn page(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Query(news): Query<News>,
) -> Result {
    let all = accounts::list_all(&app.db).await?;
    let from_files = accounts::from_files(&app.db).await?;
    let groups = groups(all);
    render(AccountsPage {
        shell: Shell::load(&app, &headers, csrf).await?,
        worth: worth(&groups),
        groups,
        connections: sync::statuses(&app.db).await?,
        from_files,
        key_file: app.config.key_file.display().to_string(),
        news,
        simplefin: SIMPLEFIN,
    })
}

#[derive(Deserialize)]
pub struct Change {
    kind: String,
    /// A switch, so it's missing when it's off.
    tracked: Option<String>,
}

pub async fn change(State(app): AppState, Path(id): Path<i64>, Form(form): Form<Change>) -> Result {
    let Some(kind) = Kind::from_name(&form.kind) else {
        return Ok(pages::stale_form());
    };
    accounts::change(&app.db, id, kind, form.tracked.is_some()).await?;
    Ok(Redirect::to(PAGE).into_response())
}

#[derive(Deserialize)]
pub struct Merge {
    into: i64,
}

pub async fn merge(State(app): AppState, Path(id): Path<i64>, Form(form): Form<Merge>) -> Result {
    if !sync::merge(&app.db, id, form.into).await? {
        return Ok(pages::stale_form());
    }
    Ok(Redirect::to(PAGE).into_response())
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum TokenStatus {
    #[default]
    Empty,
    Good,
    Bad,
}

#[derive(Template)]
#[template(path = "connect.html")]
struct ConnectPage {
    shell: Shell,
    token: String,
    token_status: TokenStatus,
    problem: Option<Problem>,
    replace: Option<i64>,
    simplefin: &'static str,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Connect {
    token: String,
    /// The connection that this is a new token for.
    replace: Option<i64>,
}

pub async fn connect_page(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Query(Connect { replace, .. }): Query<Connect>,
) -> Result {
    render(ConnectPage {
        shell: Shell::load(&app, &headers, csrf).await?,
        token: String::new(),
        token_status: TokenStatus::Empty,
        problem: None,
        replace,
        simplefin: SIMPLEFIN,
    })
}

#[derive(Template)]
#[template(path = "_token_status.html")]
struct TokenBadge {
    token_status: TokenStatus,
}

fn check(app: &App, token: &str) -> TokenStatus {
    if token.trim().is_empty() {
        TokenStatus::Empty
    } else if app.syncer.read_token(token).is_some() {
        TokenStatus::Good
    } else {
        TokenStatus::Bad
    }
}

pub async fn check_token(State(app): AppState, Form(form): Form<Connect>) -> Result {
    render(TokenBadge {
        token_status: check(&app, &form.token),
    })
}

pub async fn connect(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Form(form): Form<Connect>,
) -> Result {
    let problem = match app.syncer.read_token(&form.token) {
        None => None,
        Some(token) => {
            let (syncer, replace) = (app.syncer.clone(), form.replace);
            // On its own, so that closing the page can't lose what a used-up token gave.
            let work = tokio::spawn(async move {
                match syncer.connect(token, replace).await? {
                    Ok(id) => syncer.sync_now(id).await.map(Ok),
                    Err(problem) => Ok(Err(problem)),
                }
            });
            match work.await?? {
                Ok(outcome) => return Ok(after_sync(outcome)),
                Err(problem) => Some(problem),
            }
        }
    };
    let token_status = match check(&app, &form.token) {
        TokenStatus::Empty => TokenStatus::Bad,
        other => other,
    };
    render_with_problems(ConnectPage {
        shell: Shell::load(&app, &headers, csrf).await?,
        token: form.token,
        token_status,
        problem,
        replace: form.replace,
        simplefin: SIMPLEFIN,
    })
}

fn after_sync(outcome: Outcome) -> axum::response::Response {
    let to = match outcome {
        Outcome::Done { new_accounts: 0 } => format!("{PAGE}?checked=done"),
        Outcome::Done { new_accounts } => format!("{PAGE}?found={new_accounts}"),
        Outcome::Failed(_) => format!("{PAGE}?checked=failed"),
        Outcome::TooSoon => format!("{PAGE}?checked=soon"),
        Outcome::Gone => PAGE.to_owned(),
    };
    Redirect::to(&to).into_response()
}

pub async fn sync_now(State(app): AppState, Path(id): Path<i64>) -> Result {
    let syncer = app.syncer.clone();
    let outcome = tokio::spawn(async move { syncer.sync_now(id).await }).await??;
    Ok(after_sync(outcome))
}

pub async fn disconnect(State(app): AppState, Path(id): Path<i64>) -> Result {
    sync::disconnect(&app.db, id).await?;
    Ok(Redirect::to(PAGE).into_response())
}
