//! This month's spending next to last month's, for the overview.

use jiff::{ToSpan, civil::Date};

use super::{
    App,
    chart::{self, Plot},
    pages::today,
};
use crate::{
    money::Money,
    months,
    spending::{Spending, month_before},
    ui,
};

pub struct Card {
    pub month: Date,
    pub before: Date,
    pub spent: Money,
    /// "$285 less than this time last month", if there was anything to compare with.
    pub change: Option<String>,
    pub plot: Plot,
}

pub async fn card(app: &App) -> anyhow::Result<Option<Card>> {
    let today = today();
    let (month, before) = (months::first(today), month_before(months::first(today)));
    let spending = Spending::load(&app.db).await?;
    if spending.spent(before, today) == 0 {
        return Ok(None);
    }
    let sums = |start: Date, end: Date| {
        let days = start.series(1.day()).take_while(move |d| *d <= end);
        days.map(|day| (day, spending.spent(start, day)))
            .collect::<Vec<_>>()
    };
    let words = |(day, sum): (Date, i64)| (day.strftime("Spent by %B %-d").to_string(), sum);
    let now: Vec<_> = sums(month, today).into_iter().map(words).collect();
    let is_known = spending.oldest().is_some_and(|d| d <= before);
    let last: Vec<i64> = if is_known {
        let days = sums(before, before.last_of_month()).into_iter();
        days.map(|(_, sum)| sum).collect()
    } else {
        Vec::new()
    };
    let spent = spending.spent(month, today);
    let change = spent.saturating_sub(spending.spent(before, month_before(today)));
    let amount = ui::whole(spending.money(change).size());
    let change = match change {
        0 => "The same as this time last month".into(),
        1.. => format!("{amount} more than this time last month"),
        _ => format!("{amount} less than this time last month"),
    };
    Ok(Some(Card {
        month,
        before,
        spent: spending.money(spent),
        change: is_known.then_some(change),
        plot: chart::plot(spending.currency, &now, &last, now.len() - 1, true),
    }))
}
