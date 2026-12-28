//! What came in during each pay period.

use askama::Template;
use axum::{
    Extension, Form,
    extract::{Path, Query, State},
    http::HeaderMap,
    response::{IntoResponse, Redirect},
};
use jiff::civil::Date;
use serde::Deserialize;

use super::{
    App, AppState, Csrf, Result, Token,
    pages::{self, Shell, today},
    plan::span,
    render,
    transactions::safe_back,
};
use crate::{
    income::{self, Deposit, Period, Source},
    money::Money,
    plan::Plan,
    ui,
};

const PAGE: &str = "/income";

/// How many periods the chart shows, which is half a year for most people, and how many the
/// list shows at first. The details of the newest one are open.
const BARS: usize = 13;
const LISTED: usize = 7;
/// How many sources of a period are always in view. One more doesn't hide just that one.
const SOURCES: usize = 6;
/// How many entries that don't count are always in view.
const OTHERS: usize = 6;
const HEIGHT: i64 = 200;

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Asked {
    /// Not empty to list every period.
    all: String,
    /// The first day of a period whose details are open.
    open: String,
}

/// The income of one period, or what the next payday brings.
struct Bar {
    /// The first day of the period, if it's in the list.
    start: Option<Date>,
    label: String,
    /// "Dec 23 – Jan 5, $4,200.00"
    words: String,
    amount: String,
    regular: i64,
    other: i64,
    is_now: bool,
    is_listed: bool,
}

struct Listed {
    start: Date,
    total: Money,
    days: String,
    /// The largest sources.
    sources: Vec<Source>,
    smaller: Vec<Source>,
    is_open: bool,
}

impl Listed {
    fn smaller_total(&self) -> Money {
        let sum = self.smaller.iter().map(|s| s.total.minor);
        Money::new(sum.fold(0, i64::saturating_add), self.total.currency)
    }

    /// How many sources there are besides the largest.
    fn more(&self) -> usize {
        (self.sources.len() + self.smaller.len()).saturating_sub(1)
    }
}

#[derive(Template)]
#[template(path = "income.html")]
struct Page {
    shell: Shell,
    today: Date,
    by_pay: bool,
    has_accounts: bool,
    bars: Vec<Bar>,
    /// Whether some of the income in the chart isn't regular.
    has_other: bool,
    periods: Vec<Listed>,
    /// What came in but doesn't count.
    others: Vec<Deposit>,
    hidden_others: Vec<Deposit>,
    days: String,
    now: Money,
    next: Option<(Date, Option<(Money, bool)>)>,
    /// On average, and over how many periods that are over.
    usual: Option<(Money, usize)>,
    this_year: Money,
    is_all: bool,
    has_more: bool,
    /// The address of this page, to come back to.
    back: &'static str,
}

/// The newest periods from left to right, and then the next payday.
fn bars(plan: &Plan, periods: &[Period], listed: usize, today: Date) -> Vec<Bar> {
    let shown = &periods[..periods.len().min(BARS)];
    let next = plan.now();
    let next = next.next_pay.zip(next.next_income);
    let totals = shown.iter().map(|p| p.total.minor);
    let most = totals.chain(next.map(|(_, (minor, _))| minor)).max();
    let height = |minor: i64| {
        let part = i128::from(minor.max(0)) * i128::from(HEIGHT);
        i64::try_from(part / i128::from(most.unwrap_or(0).max(1))).unwrap_or(HEIGHT)
    };
    let is_any_regular = shown.iter().flat_map(|p| &p.income).any(|d| d.is_regular);
    let mut all: Vec<Bar> = shown
        .iter()
        .enumerate()
        .map(|(place, p)| {
            let regular = p.income.iter().filter(|d| d.is_regular || !is_any_regular);
            let regular = regular.fold(0_i64, |sum, d| sum.saturating_add(d.amount.minor));
            let regular = regular.min(p.total.minor);
            let style = if plan.is_by_pay() { "%b %-d" } else { "%b" };
            Bar {
                start: Some(p.start),
                label: p.start.strftime(style).to_string(),
                words: format!("{}, {}", span((p.start, p.end), today), p.total),
                amount: match p.total.minor {
                    0 => String::new(),
                    _ => ui::whole(p.total),
                },
                regular: height(regular),
                other: height(p.total.minor.saturating_sub(regular)),
                is_now: place == 0,
                is_listed: place < listed,
            }
        })
        .collect();
    all.reverse();
    all.extend(next.map(|(day, (minor, about))| {
        let much = ui::whole(Money::new(minor, plan.currency));
        let about = if about { "~" } else { "" };
        let label = day.strftime("%b %-d").to_string();
        Bar {
            start: None,
            words: format!("Next payday, {label}, {about}{much}"),
            label,
            amount: format!("{about}{much}"),
            regular: height(minor),
            other: 0,
            is_now: false,
            is_listed: false,
        }
    }));
    all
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
    let over = periods.iter().skip(1).take(BARS - 1);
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

    let now = periods.first().map_or(0, |p| p.total.minor);
    // Before the first money that came in, there is nothing to tell.
    let is_empty = |p: &Period| p.income.is_empty() && p.others.is_empty();
    while periods.len() > 1 && periods.last().is_some_and(is_empty) {
        periods.pop();
    }
    let is_all = !asked.all.is_empty();
    let listed = if is_all { periods.len() } else { LISTED };
    let bars = bars(&plan, &periods, listed, today);
    let has_more = periods.len() > LISTED;
    let days = periods.first().map(|p| span((p.start, p.end), today));
    periods.truncate(listed);
    let mut others: Vec<Deposit> = periods
        .iter_mut()
        .flat_map(|p| std::mem::take(&mut p.others))
        .collect();
    let hidden_others = others.split_off(others.len().min(OTHERS));
    let open: Option<Date> = asked.open.parse().ok();
    let list = periods.into_iter().enumerate().map(|(place, period)| {
        let mut sources = income::sources(period.income);
        let smaller = if sources.len() > SOURCES + 1 {
            sources.split_off(SOURCES)
        } else {
            Vec::new()
        };
        Listed {
            start: period.start,
            total: period.total,
            days: span((period.start, period.end), today),
            sources,
            smaller,
            is_open: open.map_or(place == 0, |day| day == period.start),
        }
    });
    render(Page {
        shell: Shell::load(&app, &headers, csrf).await?,
        today,
        by_pay: plan.is_by_pay(),
        has_accounts: !current.accounts.is_empty(),
        has_other: bars.iter().any(|b| b.other > 0),
        bars,
        periods: list.collect(),
        others,
        hidden_others,
        days: days.unwrap_or_default(),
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
        is_all,
        has_more,
        back: if is_all { "/income?all=yes" } else { PAGE },
    })
}

#[derive(Deserialize)]
pub struct Chosen {
    #[serde(default)]
    back: String,
}

async fn choose(app: &App, id: i64, form: &Chosen, is_income: bool) -> Result {
    if !income::choose(&app.db, id, is_income).await? {
        return Ok(pages::stale_form());
    }
    Ok(Redirect::to(safe_back(&form.back)).into_response())
}

pub async fn count(State(app): AppState, Path(id): Path<i64>, Form(form): Form<Chosen>) -> Result {
    choose(&app, id, &form, true).await
}

pub async fn leave_out(
    State(app): AppState,
    Path(id): Path<i64>,
    Form(form): Form<Chosen>,
) -> Result {
    choose(&app, id, &form, false).await
}
