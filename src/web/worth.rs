//! The chart of net worth on the overview. The accounts page has the months.

use jiff::{ToSpan, civil::Date};
use serde::Deserialize;

use super::{
    App,
    chart::{self, Plot},
    pages::today,
};
use crate::{
    accounts,
    money::{Currency, Money},
    worth::{self, Account},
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

pub struct Card {
    pub plot: Plot,
    pub now: Money,
    /// The change since the first day, and that day.
    pub change: Money,
    pub first: Date,
    pub middle: Date,
    pub range: &'static str,
}

impl Card {
    pub fn ranges(&self) -> [(&'static str, &'static str); 4] {
        RANGES
    }

    fn new(all: &[Account], currency: Currency, asked: &str, today: Date) -> Option<Self> {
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
        })
    }
}

pub async fn card(app: &App, asked: &Asked) -> anyhow::Result<Option<Card>> {
    let all = worth::load(&app.db).await?;
    let currency = accounts::main_currency(&app.db).await?;
    Ok(Card::new(&all, currency, &asked.range, today()))
}
