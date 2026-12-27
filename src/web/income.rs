//! What came in during each pay period.

use askama::Template;
use axum::{
    Extension,
    extract::{Query, State},
    http::HeaderMap,
};
use jiff::civil::Date;
use serde::Deserialize;

use super::{
    AppState, Csrf, Result, Token,
    pages::{Shell, today},
    plan::span,
    render,
};
use crate::{
    income::{self, Period},
    money::Money,
    plan::Plan,
};

/// How many pay periods are on one page. That's half a year for most people.
const PER_PAGE: usize = 13;

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Asked {
    page: String,
}

#[derive(Template)]
#[template(path = "income.html")]
struct Page {
    shell: Shell,
    today: Date,
    by_pay: bool,
    has_accounts: bool,
    periods: Vec<Period>,
    is_first_page: bool,
    now: Money,
    next: Option<(Date, Option<(Money, bool)>)>,
    /// On average, and over how many periods that are over.
    usual: Option<(Money, usize)>,
    this_year: Money,
    /// The address of this page, to come back to.
    back: String,
    newer: Option<usize>,
    older: Option<usize>,
}

impl Page {
    fn days(&self, period: &Period) -> String {
        span((period.start, period.end), self.today)
    }
}

pub async fn page(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Query(asked): Query<Asked>,
) -> Result {
    let today = today();
    let plan = Plan::load(&app.db, today).await?;
    let current = plan.now();
    let mut periods = income::periods(&app.db, &plan).await?;
    let sum = |all: &mut dyn Iterator<Item = &Period>| {
        let sum = all.fold(0_i64, |sum, p| sum.saturating_add(p.total.minor));
        Money::new(sum, plan.currency)
    };
    // The first ones can be from before there was any data.
    let over = periods.iter().skip(1).take(PER_PAGE - 1);
    let over: Vec<&Period> = over.filter(|p| !p.income.is_empty()).collect();
    let usual = sum(&mut over.iter().copied());
    let usual = i64::try_from(over.len()).ok().and_then(|count| {
        let each = usual.minor.checked_div(count)?;
        Some((Money::new(each, plan.currency), over.len()))
    });
    let deposits = periods.iter().flat_map(|p| &p.income);
    let this_year = deposits
        .filter(|d| d.day.year() == today.year())
        .fold(0_i64, |sum, d| sum.saturating_add(d.amount.minor));

    let last = periods.len().saturating_sub(1) / PER_PAGE;
    let place = asked.page.parse::<usize>().unwrap_or(1);
    let place = place.clamp(1, last + 1) - 1;
    let now = periods.first().map_or(0, |p| p.total.minor);
    let mut shown: Vec<Period> = periods.drain(..).skip(place * PER_PAGE).collect();
    shown.truncate(PER_PAGE);
    render(Page {
        shell: Shell::load(&app, &headers, csrf).await?,
        today,
        by_pay: plan.is_by_pay(),
        has_accounts: !current.accounts.is_empty(),
        periods: shown,
        is_first_page: place == 0,
        now: Money::new(now, plan.currency),
        next: current.next_pay.map(|day| {
            let much = current.next_income;
            (
                day,
                much.map(|(minor, about)| (current.money(minor), about)),
            )
        }),
        usual,
        this_year: Money::new(this_year, plan.currency),
        back: match place {
            0 => "/income".into(),
            _ => format!("/income?page={}", place + 1),
        },
        newer: (place > 0).then_some(place),
        older: (place < last).then_some(place + 2),
    })
}
