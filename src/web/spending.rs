//! Spending over time, by month and category.

use askama::Template;
use axum::{
    Extension,
    extract::{Query, State},
    http::HeaderMap,
};
use jiff::{ToSpan, civil::Date};
use serde::Deserialize;

use super::{
    App, AppState, Csrf, Result, Token,
    chart::{self, Bars, Plot},
    pages::{Shell, today},
    render,
};
use crate::{
    money::Money,
    months,
    spending::{Only, Spending, month_before},
    ui,
};

const PAGE: &str = "/spending";
/// How many months the chart shows.
const MONTHS: usize = 12;

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Asked {
    /// Such as 2026-12.
    month: String,
    /// A category's ID, or "none".
    category: String,
}

struct Month {
    start: Date,
    spent: Money,
    came_in: Money,
    recurring: Money,
}

impl Month {
    fn left(&self) -> Money {
        let after = self.came_in.minor.saturating_sub(self.recurring.minor);
        Money::new(after.saturating_sub(self.spent.minor), self.spent.currency)
    }
}

struct Line {
    /// For the address.
    key: String,
    name: String,
    look: String,
    spent: Money,
    /// Its part of the month, in percent.
    share: i64,
    /// Compared with the month before.
    change: Option<String>,
}

#[derive(Template)]
#[template(path = "spending.html")]
struct Page {
    shell: Shell,
    today: Date,
    month: Date,
    /// The category that this is only about: its key, name and look.
    only: Option<(String, String, String)>,
    spent: Money,
    came_in: Money,
    recurring: Money,
    change: Option<String>,
    /// What a full month usually takes.
    usual: Option<Money>,
    months: Vec<Month>,
    chart: Bars,
    lines: Vec<Line>,
    is_empty: bool,
}

impl Page {
    fn left(&self) -> Money {
        let after = self.came_in.minor.saturating_sub(self.recurring.minor);
        Money::new(after.saturating_sub(self.spent.minor), self.spent.currency)
    }

    fn key(&self, month: impl std::borrow::Borrow<Date>) -> String {
        month.borrow().strftime("%Y-%m").to_string()
    }

    /// The address of a month, about the same category.
    fn link(&self, month: &Date) -> String {
        let key = self.key(month);
        match &self.only {
            Some((category, ..)) => format!("{PAGE}?month={key}&category={category}"),
            None => format!("{PAGE}?month={key}"),
        }
    }

    fn is_this_month(&self) -> bool {
        self.month == months::first(self.today)
    }
}

/// "$285 less than this time last month", if there was anything to compare with.
pub fn compare(spending: &Spending, month: Date, today: Date, only: Only) -> Option<String> {
    let before = month_before(month);
    if spending.oldest()? > before {
        return None;
    }
    let is_now = months::first(today) == month;
    let (end, until) = if is_now {
        (today, month_before(today))
    } else {
        (month.last_of_month(), before.last_of_month())
    };
    let change = spending
        .spent(month, end, only)
        .saturating_sub(spending.spent(before, until, only));
    let than = if is_now {
        "this time last month".to_owned()
    } else {
        before.strftime("%B").to_string()
    };
    let amount = ui::whole(spending.money(change).size());
    Some(match change {
        0 => format!("The same as {than}"),
        1.. => format!("{amount} more than {than}"),
        _ => format!("{amount} less than {than}"),
    })
}

/// This month's spending so far next to last month's, for the overview.
pub struct Card {
    pub month: Date,
    pub before: Date,
    pub spent: Money,
    pub change: Option<String>,
    pub plot: Plot,
}

pub async fn card(app: &App) -> anyhow::Result<Option<Card>> {
    let today = today();
    let (month, before) = (months::first(today), month_before(months::first(today)));
    let spending = Spending::load(&app.db).await?;
    if spending.spent(before, today, None) == 0 {
        return Ok(None);
    }
    let sums = |start: Date, end: Date| {
        let days = start.series(1.day()).take_while(move |d| *d <= end);
        days.map(|day| (day, spending.spent(start, day, None)))
            .collect::<Vec<_>>()
    };
    let words = |(day, sum): (Date, i64)| (day.strftime("Spent by %B %-d").to_string(), sum);
    let now: Vec<_> = sums(month, today).into_iter().map(words).collect();
    let last: Vec<i64> = if spending.oldest().is_some_and(|d| d <= before) {
        let days = sums(before, before.last_of_month()).into_iter();
        days.map(|(_, sum)| sum).collect()
    } else {
        Vec::new()
    };
    Ok(Some(Card {
        month,
        before,
        spent: spending.money(spending.spent(month, today, None)),
        change: compare(&spending, month, today, None),
        plot: chart::plot(spending.currency, &now, &last, now.len() - 1, true),
    }))
}

pub async fn page(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Query(asked): Query<Asked>,
) -> Result {
    let today = today();
    let this = months::first(today);
    let spending = Spending::load(&app.db).await?;
    let oldest = spending.oldest().map_or(this, months::first).min(this);
    let month = months::read(&asked.month).unwrap_or(this);
    let month = month.clamp(oldest, this);

    let look = |id: Option<i64>| {
        let known = spending.categories.iter().find(|c| Some(c.id) == id);
        known.map_or(("none".into(), "No category".into(), "none".into()), |c| {
            (c.id.to_string(), c.name.clone(), c.look.clone())
        })
    };
    let id: Option<i64> = asked.category.parse().ok();
    let is_known = spending.categories.iter().any(|c| Some(c.id) == id);
    let only: Only = match asked.category.as_str() {
        "none" => Some(None),
        _ if is_known => Some(id),
        _ => None,
    };

    // The last twelve months, or the ones up to an older month.
    let reach = i64::try_from(MONTHS).unwrap_or(12) - 1;
    let last = if month < this.saturating_sub(reach.months()) {
        month
    } else {
        this
    };
    // Without the empty ones before the first transaction, but never just a few.
    let covered = |start: &Date| *start >= oldest || *start > last.saturating_sub(6.months());
    let months: Vec<Month> = (0..=reach)
        .rev()
        .map(|back| last.saturating_sub(back.months()))
        .filter(covered)
        .map(|start| {
            let end = start.last_of_month();
            Month {
                start,
                spent: spending.money(spending.spent(start, end, only)),
                came_in: spending.money(spending.came_in(start, end)),
                recurring: spending.money(spending.recurring(start, end)),
            }
        })
        .collect();
    let amounts: Vec<i64> = months.iter().map(|m| m.spent.minor).collect();
    // Only whole months that are covered from their first day.
    let first_day = spending.oldest();
    let full = months
        .iter()
        .filter(|m| m.start < this && first_day.is_some_and(|d| d <= m.start));
    let full: Vec<i128> = full.map(|m| i128::from(m.spent.minor)).collect();
    let usual = full.iter().sum::<i128>().checked_div(full.len() as i128);

    let end = month.last_of_month();
    let total = spending.spent(month, end, None);
    let lines = spending.by_category(month, end).into_iter();
    let lines = lines.filter(|(_, minor)| *minor != 0).map(|(id, minor)| {
        let (key, name, look) = look(id);
        let share = i128::from(minor.max(0)) * 100 / i128::from(total.max(1));
        Line {
            key,
            name,
            look,
            spent: spending.money(minor),
            share: i64::try_from(share).unwrap_or(100).min(100),
            change: compare(&spending, month, today, Some(id)),
        }
    });
    render(Page {
        shell: Shell::load(&app, &headers, csrf).await?,
        today,
        month,
        spent: spending.money(spending.spent(month, end, only)),
        came_in: spending.money(spending.came_in(month, end)),
        recurring: spending.money(spending.recurring(month, end)),
        change: compare(&spending, month, today, only),
        usual: usual
            .and_then(|m| i64::try_from(m).ok())
            .map(|m| spending.money(m)),
        chart: chart::bars(spending.currency, &amounts),
        lines: lines.collect(),
        only: only.map(look),
        is_empty: spending.oldest().is_none(),
        months,
    })
}
