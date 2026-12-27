//! Net worth over time.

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
    chart::{self, Plot},
    pages::{Shell, today},
    render,
};
use crate::{
    accounts,
    money::{Currency, Money},
    months,
    worth::{self, Account, GROUPS},
};

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Asked {
    /// One of the names in `RANGES`.
    range: String,
}

const RANGES: [(&str, &str); 4] = [("1m", "1M"), ("3m", "3M"), ("1y", "1Y"), ("all", "All")];
/// The least that "All" shows.
const LEAST_DAYS: i64 = 30;

/// The chart, on its own page and on the overview.
pub struct Card {
    pub plot: Plot,
    pub now: Money,
    /// The change since the first day, and that day.
    pub change: Money,
    pub first: Date,
    pub middle: Date,
    pub range: &'static str,
    /// The address of the page it's on.
    pub at: &'static str,
}

impl Card {
    pub fn ranges(&self) -> [(&'static str, &'static str); 4] {
        RANGES
    }

    fn new(
        all: &[Account],
        currency: Currency,
        asked: &str,
        at: &'static str,
        today: Date,
    ) -> Option<Self> {
        let since = worth::since(all, currency)?;
        let range = RANGES.iter().find(|r| r.0 == asked).map_or("3m", |r| r.0);
        let from = match range {
            "1m" => today.saturating_sub(1.month()),
            "1y" => today.saturating_sub(1.year()),
            "all" => since.min(today.saturating_sub(LEAST_DAYS.days())),
            _ => today.saturating_sub(3.months()),
        };
        let days = worth::over_time(all, currency, from, today);
        let (first, now) = (*days.first()?, days.last()?.1);
        let points: Vec<(String, i64)> = days
            .iter()
            .map(|(day, minor)| {
                let style = if day.year() == today.year() {
                    "%B %-d"
                } else {
                    "%B %-d, %Y"
                };
                let words = format!("Net worth on {}", day.strftime(style));
                (words, *minor)
            })
            .collect();
        Some(Self {
            plot: chart::plot(currency, &points, &[], points.len() - 1, false),
            now: Money::new(now, currency),
            change: Money::new(now.saturating_sub(first.1), currency),
            first: first.0,
            middle: days[days.len() / 2].0,
            range,
            at,
        })
    }
}

pub async fn card(app: &App, asked: &Asked, at: &'static str) -> anyhow::Result<Option<Card>> {
    let all = worth::load(&app.db).await?;
    let currency = accounts::main_currency(&app.db).await?;
    Ok(Card::new(&all, currency, &asked.range, at, today()))
}

struct Month {
    /// Its last day, or today.
    day: Date,
    groups: Vec<Money>,
    total: Money,
    /// Since the month before.
    change: Option<Money>,
}

#[derive(Template)]
#[template(path = "net_worth.html")]
struct Page {
    shell: Shell,
    today: Date,
    card: Option<Card>,
    /// The groups that have accounts.
    groups: Vec<&'static str>,
    months: Vec<Month>,
    /// Accounts without a balance, by ID and name.
    unknown: Vec<(i64, String)>,
    /// How many are in another currency.
    left_out: usize,
}

pub async fn page(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Query(asked): Query<Asked>,
) -> Result {
    let today = today();
    let all = worth::load(&app.db).await?;
    let currency = accounts::main_currency(&app.db).await?;
    let mine = || {
        let all = all.iter();
        all.filter(|a| a.tracked && a.currency == currency && a.latest().is_some())
    };
    let used: Vec<usize> = (0..GROUPS.len())
        .filter(|place| mine().any(|a| worth::group(a.kind) == *place))
        .collect();
    let mut months: Vec<Month> = Vec::new();
    let mut month = worth::since(&all, currency).map(months::first);
    while let Some(start) = month.filter(|m| *m <= today) {
        let day = start.last_of_month().min(today);
        let groups = worth::by_group(&all, currency, day);
        let total = worth::total(&all, currency, day);
        months.push(Month {
            day,
            groups: used
                .iter()
                .map(|g| Money::new(groups[*g], currency))
                .collect(),
            change: months
                .last()
                .map(|before| Money::new(total.minor.saturating_sub(before.total.minor), currency)),
            total,
        });
        month = Some(start.saturating_add(1.month()));
    }
    months.reverse();
    let listed = accounts::list(&app.db).await?;
    render(Page {
        shell: Shell::load(&app, &headers, csrf).await?,
        today,
        card: Card::new(&all, currency, &asked.range, "/net-worth", today),
        groups: used.iter().map(|g| GROUPS[*g].0).collect(),
        months,
        left_out: listed
            .iter()
            .filter(|a| a.currency != currency && a.balance.is_some())
            .count(),
        unknown: listed
            .into_iter()
            .filter(|a| a.balance.is_none())
            .map(|a| (a.id, a.name))
            .collect(),
    })
}
