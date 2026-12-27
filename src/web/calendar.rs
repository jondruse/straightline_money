//! The bill calendar, the balance forecast, and the feed for calendar apps.

use askama::Template;
use axum::{
    Extension,
    extract::{Path, Query, State},
    http::{HeaderMap, header},
    response::{IntoResponse, Redirect},
};
use jiff::{Timestamp, ToSpan, civil::Date};
use serde::Deserialize;

use super::{
    AppState, Csrf, Me, Result, Token,
    address::{Address, Reach},
    pages::{self, Shell, today},
    render,
};
use crate::{
    budget,
    cycles::days_between,
    feed as feeds,
    forecast::{self, Account, Move, Reason},
    money::Money,
    recurring, ui,
};

const PAGE: &str = "/calendar";
/// How many months ahead the calendar goes.
const MONTHS_AHEAD: i64 = 12;

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Asked {
    /// Such as 2026-12.
    month: String,
    /// The account to forecast.
    account: String,
    /// How many months to forecast, 1 or 3.
    ahead: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum When {
    Paid,
    /// It should have come by now.
    Late,
    Due,
    /// Money that came in, or will.
    PayDay,
}

struct Entry {
    day: Date,
    name: String,
    look: String,
    /// The subscription or bill.
    item: Option<i64>,
    price: String,
    when: When,
    account: Option<String>,
}

impl Entry {
    fn is_past(&self) -> bool {
        self.when == When::Paid
    }

    /// Whether the calendar shows it faded.
    fn is_over(&self, today: Date) -> bool {
        self.is_past() || (self.comes_in() && self.day < today)
    }

    fn comes_in(&self) -> bool {
        self.when == When::PayDay
    }

    fn words(&self) -> String {
        let day = self.day.strftime("%a, %b %-d");
        let account = self.account.as_ref();
        let account = account.map(|a| format!(", {a}")).unwrap_or_default();
        match self.when {
            When::Paid => format!("Paid {day}{account}"),
            When::Late => format!("Was due {day}{account}"),
            When::Due | When::PayDay => format!("{day}{account}"),
        }
    }
}

struct Cell {
    date: Date,
    entries: Vec<usize>,
}

#[derive(Template)]
#[template(path = "calendar.html")]
struct Page {
    shell: Shell,
    today: Date,
    month: Date,
    previous: Option<Date>,
    next: Option<Date>,
    /// Whole weeks, from Sunday.
    cells: Vec<Cell>,
    entries: Vec<Entry>,
    chart: Option<Chart>,
    /// Checking and savings accounts, by ID and name.
    choices: Vec<(i64, String)>,
    ahead: i64,
    feed: Option<Feed>,
}

impl Page {
    fn key(&self, month: impl std::borrow::Borrow<Date>) -> String {
        month.borrow().strftime("%Y-%m").to_string()
    }

    fn is_this_month(&self) -> bool {
        self.month == budget::first(self.today)
    }

    /// What the list shows. In this month, only what is still to come.
    fn listed(&self) -> Vec<&Entry> {
        let shown = self.entries.iter().filter(|e| {
            !self.is_this_month() || (!e.is_past() && (e.day >= self.today || e.when == When::Late))
        });
        shown.collect()
    }

    /// The address of another month, with the same forecast.
    fn month_link(&self, month: &Date) -> String {
        let account = self
            .chart
            .as_ref()
            .map(|c| format!("&account={}", c.account));
        let (key, account) = (self.key(month), account.unwrap_or_default());
        format!("{PAGE}?month={key}{account}&ahead={}", self.ahead)
    }

    /// The address of this page with another account or stretch of time.
    fn link(&self, account: impl std::borrow::Borrow<i64>, ahead: i64) -> String {
        let (month, account) = (self.key(self.month), account.borrow());
        format!("{PAGE}?month={month}&account={account}&ahead={ahead}")
    }
}

/// The balance of one account over time, drawn from 0 to 1000 across and 0 to 200 down.
struct Chart {
    account: i64,
    name: String,
    now: Money,
    end: (Date, Money),
    lowest: (Date, Money),
    line: String,
    area: String,
    /// Where the lowest point is, in percent.
    dot: (String, String),
    /// Where the lines behind it are, in percent, and their amounts.
    ticks: Vec<(String, String)>,
    /// Each day and its balance, for the script that shows them.
    points: String,
    middle: Date,
    /// The days when something happens, what, the change, and what is left.
    rows: Vec<(Date, String, Money, Money)>,
    a_day: Option<Money>,
    /// The day its news is from, if that's a while ago.
    old: Option<Date>,
}

impl Chart {
    fn new(account: &Account, today: Date, end: Date) -> Option<Self> {
        let mut days = account.days(today, end);
        for (_, minor) in &mut days {
            *minor = (*minor).clamp(-MOST, MOST);
        }
        let (first, last) = (*days.first()?, *days.last()?);
        let lowest = *days.iter().min_by_key(|(_, minor)| *minor)?;
        let place = days.iter().position(|d| *d == lowest)?;
        let top = days.iter().map(|d| d.1).max()?.max(0);
        let bottom = lowest.1.min(0);
        let unit = 10_i64.pow(account.currency.decimals());
        let step = step(top.saturating_sub(bottom), unit);
        // Room for whole steps, so that the lines behind it mean something.
        let top = top.saturating_add(step - 1).div_euclid(step) * step;
        let top = if top == bottom { step } else { top };
        let bottom = bottom.div_euclid(step) * step;
        // Only for drawing, so rounding is fine here.
        let share = |minor: i64| (top - minor) as f64 / (top - bottom) as f64;
        let x = |n: usize| n as f64 / (days.len().max(2) - 1) as f64;
        let mut line = String::new();
        for (n, (_, minor)) in days.iter().enumerate() {
            let letter = if n == 0 { 'M' } else { 'L' };
            line += &format!("{letter}{:.1} {:.1}", x(n) * 1000.0, share(*minor) * 200.0);
        }
        let zero = share(0) * 200.0;
        let area = format!("{line}L1000 {zero:.1}L0 {zero:.1}Z");
        let percent = |part: f64| format!("{:.2}%", part * 100.0);
        let ticks = (0..=(top - bottom) / step).map(|n| {
            let minor = bottom + n * step;
            (percent(share(minor)), ui::whole(account.money(minor)))
        });
        let points: Vec<String> = days
            .iter()
            .map(|(day, minor)| {
                let words = [
                    day.strftime("%B %-d").to_string(),
                    ui::whole(account.money(minor)),
                    percent(share(*minor)),
                ];
                words.join("|")
            })
            .collect();

        let mut rows: Vec<(Date, String, Money, Money)> = Vec::new();
        for (n, (day, minor)) in days.iter().enumerate() {
            // What is late counts from the first day after the balance.
            let is_first = n == 1 && account.known == today;
            let mine = account
                .moves
                .iter()
                .filter(|m| (m.day == *day && n > 0) || (is_first && m.day < *day));
            let mine: Vec<&Move> = mine.collect();
            if !mine.is_empty() {
                let names: Vec<&str> = mine.iter().map(|m| m.name.as_str()).collect();
                let change = mine.iter().fold(0_i64, |s, m| s.saturating_add(m.minor));
                let (change, left) = (account.money(change), account.money(minor));
                rows.push((*day, ui::list_names(&names), change, left));
            }
        }
        Some(Self {
            account: account.id,
            name: account.name.clone(),
            now: account.money(first.1),
            end: (last.0, account.money(last.1)),
            lowest: (lowest.0, account.money(lowest.1)),
            dot: (percent(x(place)), percent(share(lowest.1))),
            line,
            area,
            ticks: ticks.collect(),
            points: points.join(";"),
            middle: days[days.len() / 2].0,
            rows,
            a_day: account.a_day(),
            old: (account.known < today).then_some(account.known),
        })
    }
}

/// More than anyone has, and small enough to draw.
const MOST: i64 = 1_000_000_000_000_000;

/// A round amount that divides a range into two to five parts.
fn step(range: i64, unit: i64) -> i64 {
    let mut step = unit;
    loop {
        for times in [1, 2, 5] {
            let step = step.saturating_mul(times);
            if step.saturating_mul(4) >= range {
                return step;
            }
        }
        step = step.saturating_mul(10);
    }
}

struct Feed {
    link: String,
    /// The same, in the form that opens a calendar app.
    open: String,
    reach: Reach,
}

pub async fn page(
    State(app): AppState,
    Extension(me): Me,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Query(asked): Query<Asked>,
) -> Result {
    let today = today();
    let this = budget::first(today);
    let items = recurring::load(&app.db).await?;
    let last = this.saturating_add(MONTHS_AHEAD.months());
    let oldest = recurring::oldest(&app.db)
        .await?
        .map_or(this, budget::first);
    let month = budget::read_month(&asked.month).unwrap_or(this);
    let month = month.clamp(oldest.min(this), last);
    let month_end = month.last_of_month();

    let ahead = if asked.ahead == "3" { 3 } else { 1 };
    let end = today.saturating_add(ahead.months());
    let accounts = forecast::load(&app.db, &items, today, end.max(month_end)).await?;

    let mut entries = Vec::new();
    for item in &items {
        let make = |day, price, when| Entry {
            day,
            name: item.name.clone(),
            look: item.look().to_owned(),
            item: Some(item.id),
            price,
            when,
            account: item.account.as_ref().map(|a| a.1.clone()),
        };
        let paid = item.charges_in(month, month_end);
        entries.extend(paid.map(|c| make(c.day, item.money(c.cents).to_string(), When::Paid)));
        let late = item.late(today).filter(|d| (month..=month_end).contains(d));
        entries.extend(late.map(|d| make(d, item.price(), When::Late)));
        if month_end >= today {
            let due = item.due(month.max(today), month_end).into_iter();
            entries.extend(due.map(|d| make(d, item.price(), When::Due)));
        }
    }
    for account in &accounts {
        let expected = account.moves.iter().filter(|m| m.reason == Reason::Income);
        let all = account.received.iter().chain(expected);
        for m in all.filter(|m| (month..=month_end).contains(&m.day)) {
            let about = if m.about { "~" } else { "" };
            entries.push(Entry {
                day: m.day,
                name: m.name.clone(),
                look: m.look.clone(),
                item: None,
                price: format!("+{about}{}", account.money(m.minor)),
                when: When::PayDay,
                account: Some(account.name.clone()),
            });
        }
    }
    entries.sort_by(|a, b| (a.day, &a.name).cmp(&(b.day, &b.name)));

    let start = month.saturating_sub(i64::from(month.weekday().to_sunday_zero_offset()).days());
    let weeks = (days_between(start, month_end) + 7) / 7;
    let cells = (0..weeks * 7).map(|n| {
        let date = start.saturating_add(n.days());
        let mine = entries.iter().enumerate().filter(|(_, e)| e.day == date);
        Cell {
            date,
            entries: mine.map(|(place, _)| place).collect(),
        }
    });

    let chosen = accounts.iter().find(|a| a.id.to_string() == asked.account);
    let chosen = chosen.or(accounts.first());
    let feed = feeds::token(&app.db, me.id).await?.map(|token| {
        let address = Address::of(&app.config, &headers);
        let link = format!("{}/feeds/{token}.ics", address.url);
        let rest = link.split_once("://").map_or("", |(_, rest)| rest);
        Feed {
            open: format!("webcal://{rest}"),
            link,
            reach: address.reach,
        }
    });
    render(Page {
        shell: Shell::load(&app, &headers, csrf).await?,
        today,
        month,
        previous: (month > oldest).then(|| month.saturating_sub(1.month())),
        next: (month < last).then(|| month.saturating_add(1.month())),
        cells: cells.collect(),
        chart: chosen.and_then(|a| Chart::new(a, today, end)),
        choices: accounts.iter().map(|a| (a.id, a.name.clone())).collect(),
        entries,
        ahead,
        feed,
    })
}

/// Makes a feed link, or replaces it.
pub async fn renew(State(app): AppState, Extension(me): Me) -> Result {
    feeds::renew(&app.db, me.id).await?;
    Ok(Redirect::to("/calendar#feed").into_response())
}

pub async fn turn_off(State(app): AppState, Extension(me): Me) -> Result {
    feeds::turn_off(&app.db, me.id).await?;
    Ok(Redirect::to("/calendar#feed").into_response())
}

pub async fn feed(State(app): AppState, Path(file): Path<String>) -> Result {
    let token = file.strip_suffix(".ics").unwrap_or_default();
    if !feeds::is_known(&app.db, token).await? {
        return Ok(pages::not_found().await);
    }
    let items = recurring::load(&app.db).await?;
    let text = feeds::write(&items, today(), Timestamp::now());
    let headers = [(header::CONTENT_TYPE, "text/calendar; charset=utf-8")];
    Ok((headers, text).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_are_round_amounts() {
        assert_eq!(step(648_022, 100), 200_000);
        assert_eq!(step(40_000, 100), 10_000);
        assert_eq!(step(0, 100), 100);
        assert_eq!(step(2 * MOST, 100), MOST / 2);
    }
}
