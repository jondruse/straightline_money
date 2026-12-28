use askama::Template;
use axum::{
    Extension, Form,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Redirect},
};
use serde::Deserialize;

use super::{
    App, AppState, Csrf, Result, Token,
    pages::{self, Shell},
    render,
};
use crate::{
    accounts::{self, Listed},
    categories::{self, Category},
    loans,
    transactions::{self, Decision, Filter, PER_PAGE, Totals, Transaction},
    ui,
};

const PAGE: &str = "/transactions";

/// The totals next to the list.
struct Summary {
    /// Whether this replaces the one on the page after a change.
    swap: bool,
    period: String,
    count: usize,
    transfers: usize,
    totals: Vec<Totals>,
}

impl Summary {
    async fn load(app: &App, filter: &Filter, swap: bool) -> Result<Self> {
        let (count, transfers, totals) = transactions::totals(&app.db, filter).await?;
        Ok(Self {
            swap,
            period: month_name(&filter.month).unwrap_or_else(|| "all dates".into()),
            count,
            transfers,
            totals,
        })
    }
}

/// "December 2026" for 2026-12
fn month_name(month: &str) -> Option<String> {
    let day: jiff::civil::Date = format!("{month}-01").parse().ok()?;
    Some(day.strftime("%B %Y").to_string())
}

/// "Use Groceries for all 83 of these?", after a choice that could become a rule.
struct Offer {
    text: String,
    category: i64,
    name: String,
    others: i64,
}

struct Entry {
    transaction: Transaction,
    /// Set on the first transaction of each day.
    heading: Option<String>,
    offer: Option<Offer>,
}

#[derive(Template)]
#[template(path = "transactions.html")]
struct ListPage {
    shell: Shell,
    filter: Filter,
    accounts: Vec<Listed>,
    categories: Vec<Category>,
    months: Vec<(String, String)>,
    entries: Vec<Entry>,
    summary: Summary,
    /// Where changes return to: this same list.
    back: String,
    newer: Option<String>,
    older: Option<String>,
}

pub async fn list(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Query(filter): Query<Filter>,
) -> Result {
    let mut last = None;
    let entries = transactions::list(&app.db, &filter)
        .await?
        .into_iter()
        .map(|transaction| {
            let is_first = last.replace(transaction.day) != Some(transaction.day);
            Entry {
                heading: is_first.then(|| ui::day_name(transaction.day)),
                transaction,
                offer: None,
            }
        })
        .collect();
    let summary = Summary::load(&app, &filter, false).await?;
    let page = filter.page();
    let months = transactions::months(&app.db).await?;
    render(ListPage {
        shell: Shell::load(&app, &headers, csrf).await?,
        accounts: accounts::list(&app.db).await?,
        categories: categories::all(&app.db).await?,
        months: months
            .into_iter()
            .filter_map(|m| Some((month_name(&m)?, m)))
            .map(|(name, m)| (m, name))
            .collect(),
        entries,
        back: address(&filter, page),
        newer: (page > 0).then(|| address(&filter, page - 1)),
        older: ((page + 1) * PER_PAGE < summary.count).then(|| address(&filter, page + 1)),
        summary,
        filter,
    })
}

fn address(filter: &Filter, page: usize) -> String {
    let page = if page == 0 {
        String::new()
    } else {
        (page + 1).to_string()
    };
    let fields: Vec<(&str, &str)> = [
        ("q", filter.q.trim()),
        ("account", &filter.account),
        ("category", &filter.category),
        ("month", &filter.month),
        ("page", &page),
    ]
    .into_iter()
    .filter(|(_, v)| !v.is_empty())
    .collect();
    match serde_urlencoded::to_string(fields) {
        Ok(query) if !query.is_empty() => format!("{PAGE}?{query}"),
        _ => PAGE.into(),
    }
}

/// Where to go after a change. Only pages of this app, whatever the form says.
pub fn safe_back(back: &str) -> &str {
    let ours = [PAGE, "/categories", "/recurring", "/income"]
        .iter()
        .any(|page| {
            back.strip_prefix(page)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(['?', '/']))
        });
    if ours && back.bytes().all(|b| b.is_ascii_graphic()) {
        back
    } else {
        PAGE
    }
}

#[derive(Template)]
#[template(path = "transaction.html")]
struct DetailPage {
    shell: Shell,
    t: Transaction,
    categories: Vec<Category>,
    /// The loans that this could be a payment for.
    loans: Vec<Listed>,
    stem: String,
    back: String,
    problem: Option<&'static str>,
}

async fn loans_for(app: &App, t: &Transaction) -> anyhow::Result<Vec<Listed>> {
    let mut all = accounts::list(&app.db).await?;
    let can_pay = t.counts && t.amount.minor < 0 && !t.loan_is_regular;
    all.retain(|a| can_pay && a.kind.is_loan() && a.currency == t.amount.currency);
    Ok(all)
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Back {
    back: String,
}

pub async fn detail(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Query(Back { back }): Query<Back>,
) -> Result {
    let Some(t) = transactions::find(&app.db, id).await? else {
        return Ok(pages::not_found().await);
    };
    render(DetailPage {
        shell: Shell::load(&app, &headers, csrf).await?,
        stem: categories::payee_stem(&t.description),
        loans: loans_for(&app, &t).await?,
        t,
        categories: categories::all(&app.db).await?,
        back: safe_back(&back).to_owned(),
        problem: None,
    })
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Choice {
    category: String,
    /// Whether to make a rule too, for payees that contain `text`.
    always: Option<String>,
    text: String,
    back: String,
    /// The loan that it pays. Only the page of one transaction asks for it.
    loan: Option<String>,
}

#[derive(Template)]
#[template(path = "_transaction_changed.html")]
struct Changed {
    csrf: String,
    entry: Entry,
    categories: Vec<Category>,
    back: String,
    summary: Summary,
}

pub async fn choose(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Form(form): Form<Choice>,
) -> Result {
    let Some(before) = transactions::find(&app.db, id).await? else {
        return Ok(pages::not_found().await);
    };
    let Some(decision) = Decision::read(&form.category) else {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    };
    let back = safe_back(&form.back).to_owned();
    let text = form.text.trim();
    let problem = match decision {
        _ if form.always.is_none() => None,
        Decision::Category(_) => categories::rule_problem(text),
        _ => Some("Choose a category to use every time, or turn this off."),
    };
    if problem.is_some() {
        return super::render_with_problems(DetailPage {
            shell: Shell::load(&app, &headers, csrf).await?,
            stem: text.to_owned(),
            loans: loans_for(&app, &before).await?,
            t: before,
            categories: categories::all(&app.db).await?,
            back,
            problem,
        });
    }
    if !transactions::decide(&app.db, id, decision).await? {
        return Ok(pages::stale_form());
    }
    if let Some(loan) = &form.loan {
        let loan = loan.parse::<i64>().ok();
        if loan != before.loan && !loans::choose_loan(&app.db, id, loan).await? {
            return Ok(pages::stale_form());
        }
    }
    if form.always.is_some()
        && let Decision::Category(category) = decision
    {
        categories::add_rule(&app.db, text, category).await?;
    }
    // The list asks for one entry. A whole form also comes from htmx, but it needs a page.
    if !headers.contains_key("hx-request") || headers.contains_key("hx-boosted") {
        return Ok(Redirect::to(&back).into_response());
    }

    let Some(transaction) = transactions::find(&app.db, id).await? else {
        return Ok(pages::not_found().await);
    };
    let mut offer = None;
    if let (Decision::Category(category), Some(chosen)) = (decision, &transaction.category) {
        let text = categories::payee_stem(&transaction.description);
        let others = transactions::would_change(&app.db, &text, category).await?;
        if others > 0 && categories::rule_problem(&text).is_none() {
            offer = Some(Offer {
                text,
                category,
                name: chosen.name.clone(),
                others,
            });
        }
    }
    let query = back.split_once('?').map_or("", |(_, q)| q);
    let filter: Filter = serde_urlencoded::from_str(query).unwrap_or_default();
    render(Changed {
        csrf,
        entry: Entry {
            transaction,
            heading: None,
            offer,
        },
        categories: categories::all(&app.db).await?,
        summary: Summary::load(&app, &filter, true).await?,
        back,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_returns_to_pages_of_this_app() {
        for good in [
            "/transactions",
            "/transactions?q=a%20b&page=2",
            "/categories",
        ] {
            assert_eq!(safe_back(good), good);
        }
        for bad in [
            "",
            "//evil.example",
            "https://evil.example",
            "/transactionsevil",
            "/",
            "/transactions\r\nSet-Cookie: a=b",
            "/transactions?q=é",
        ] {
            assert_eq!(safe_back(bad), PAGE, "{bad}");
        }
    }
}
