//! Recurring payments: bills, rent, subscriptions and anything else that repeats.

use askama::Template;
use axum::{
    Extension, Form,
    extract::{Path, Query, State},
    http::HeaderMap,
    response::{IntoResponse, Redirect, Response},
};
use jiff::{ToSpan, civil::Date};
use serde::Deserialize;

use super::{
    App, AppState, Csrf, Result, Token,
    pages::{self, Shell, today},
    render, render_with_problems, typed_amount,
};
use crate::{
    accounts::{self, Listed},
    categories::{self, Category},
    cycles::Every,
    money::{Currency, Money},
    plan::{Allocated, Period, Plan, When},
    recurring::{self, Cost, Details, Flag, Item, Kind, SERVICES, State as Status},
    ui,
};

const PAGE: &str = "/recurring";

/// How many days the chart shows, how many charges the details show, and their heights.
const DAYS: usize = 35;
const CHARGES: usize = 6;
const DAY_HEIGHT: i64 = 180;
const CHARGE_HEIGHT: i64 = 78;
/// So that people can see a small one next to a large one.
const LEAST_HEIGHT: i64 = 4;

/// "31", or "Jan 1" when the month changes.
struct Day {
    label: String,
    is_today: bool,
    is_payday: bool,
    due: Option<Due>,
}

/// Everything that charges on one day.
struct Due {
    /// The one that costs the most.
    item: i64,
    look: String,
    /// "Dec 29, Electric ~$144.30, Internet $80.00"
    words: String,
    sum: String,
    height: i64,
}

/// One charge in the details.
pub struct Bar {
    pub price: String,
    pub when: String,
    pub height: i64,
    pub went_up: bool,
}

/// The switches are on Plan too. There they also know the day of the payment and the start of
/// the period, to come back to the same place.
pub type Place = Option<(Date, Date)>;
pub const NOWHERE: Place = None;

/// The latest charges, the oldest first.
pub fn bars(item: &Item) -> Vec<Bar> {
    let shown = &item.charges[item.charges.len().saturating_sub(CHARGES)..];
    let most = shown.iter().map(|c| c.cents).max().unwrap_or(0);
    let style = match item.every {
        Every::Year => "%Y",
        Every::Week | Every::TwoWeeks => "%b %-d",
        _ => "%b",
    };
    let bars = shown.iter().enumerate().map(|(n, c)| Bar {
        price: short_price(item.money(c.cents)),
        when: c.day.strftime(style).to_string(),
        height: height(c.cents, most, CHARGE_HEIGHT),
        went_up: n > 0 && !item.varies() && c.cents > shown[n - 1].cents,
    });
    bars.collect()
}

struct Row<'a> {
    item: &'a Item,
    /// "Jan 6", or "Expected Dec 26".
    when: String,
    /// How many times it charges before the payday, if that's more than once.
    times: usize,
    bars: Vec<Bar>,
    is_open: bool,
}

struct Group<'a> {
    id: &'static str,
    title: String,
    /// Only for what is part of the plan now.
    sum: Option<Money>,
    rows: Vec<Row<'a>>,
}

/// "$45" or "$17.99"
fn short_price(price: Money) -> String {
    let text = price.to_string();
    text.strip_suffix(".00").map(str::to_owned).unwrap_or(text)
}

/// A part of the height that is as large as the part of the money.
fn height(minor: i64, most: i64, full: i64) -> i64 {
    let part = i128::from(minor.max(0)) * i128::from(full) / i128::from(most.max(1));
    i64::try_from(part).unwrap_or(full).max(LEAST_HEIGHT)
}

impl<'a> Row<'a> {
    fn new(item: &'a Item, plan: &Period, today: Date, open: Option<i64>) -> Self {
        let mine = |a: &&Allocated| a.item == Some(item.id) && !a.is_paid();
        let late = plan.allocated.iter().filter(mine);
        let late = late.clone().find(|a| a.when == When::Late).map(|a| a.day);
        let day = |day: Date| day.strftime("%b %-d").to_string();
        Self {
            when: match (late, item.next(today)) {
                (Some(late), _) => format!("Expected {}", day(late)),
                (None, Some(next)) => day(next),
                (None, None) => String::new(),
            },
            times: plan.allocated.iter().filter(mine).count(),
            bars: bars(item),
            is_open: open == Some(item.id),
            item,
        }
    }

    /// "Monthly", "Weekly, 2 times", or "Not counted"
    fn every(&self) -> String {
        match self.times {
            _ if !self.item.is_active() => "Not counted".into(),
            0 | 1 => self.item.every.label().into(),
            times => format!("{}, {times} times", self.item.every.label()),
        }
    }
}

#[derive(Template)]
#[template(path = "recurring.html")]
struct Page<'a> {
    shell: Shell,
    today: Date,
    /// Whether some were found that nobody has looked at yet.
    fresh: bool,
    groups: Vec<Group<'a>>,
    unsure: Vec<&'a Item>,
    cancelled: Vec<&'a Item>,
    news: Vec<(&'a Item, Flag)>,
    cost: Option<Cost>,
    days: Vec<Day>,
    /// How many days of history there are, if that's too short to find yearly ones.
    history: Option<i64>,
    has_accounts: bool,
    is_empty: bool,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Asked {
    /// The one whose details are open.
    open: String,
}

/// What charges on each of the next days.
fn coming(listed: &[&Item], today: Date, paydays: &[Date], currency: Option<Currency>) -> Vec<Day> {
    let dates = (0..DAYS as i64).map(|n| today.saturating_add(n.days()));
    let dates: Vec<Date> = dates.collect();
    let last = dates[DAYS - 1];
    let mut all: Vec<(Date, &Item)> = Vec::new();
    for item in listed {
        let days = item.due(today, last);
        // What is late can still come today.
        let late = item.late(today).map(|_| today);
        all.extend(late.into_iter().chain(days).map(|day| (day, *item)));
    }
    all.retain(|(_, item)| Some(item.currency) == currency);
    all.sort_by_key(|(day, item)| (*day, -item.cents()));
    let on = |date: Date| all.iter().filter(move |(day, _)| *day == date);
    let sum = |date: Date| on(date).fold(0_i64, |sum, (_, i)| sum.saturating_add(i.cents()));
    let most = dates.iter().map(|date| sum(*date)).max().unwrap_or(0);
    let day = |date: &Date| {
        let words: Vec<String> = on(*date)
            .map(|(_, i)| format!("{} {}", i.name, i.price()))
            .collect();
        Day {
            label: match date {
                _ if *date == today => "Today".into(),
                _ if date.day() == 1 => date.strftime("%b %-d").to_string(),
                _ => date.day().to_string(),
            },
            is_today: *date == today,
            is_payday: paydays.contains(date),
            due: on(*date).next().map(|(_, first)| Due {
                item: first.id,
                look: first.look().to_owned(),
                words: format!("{}, {}", date.strftime("%b %-d"), words.join(", ")),
                sum: ui::whole(first.money(sum(*date))),
                height: height(sum(*date), most, DAY_HEIGHT),
            }),
        }
    };
    dates.iter().map(day).collect()
}

/// What still charges in this plan, what comes later, and what doesn't count.
fn groups<'a>(
    listed: &[&'a Item],
    others: Vec<&'a Item>,
    now: &Period,
    today: Date,
    open: Option<i64>,
) -> Vec<Group<'a>> {
    let is_soon = |i: &Item| {
        let mut waiting = now.allocated.iter().filter(|a| !a.is_paid());
        waiting.any(|a| a.item == Some(i.id)) || i.next(today).is_some_and(|day| day <= now.end)
    };
    let mut listed = listed.to_vec();
    listed.sort_by_key(|i| {
        let next = i.late(today).or(i.next(today)).unwrap_or(Date::MAX);
        (next, -i.cents())
    });
    let (soon, later): (Vec<&Item>, Vec<&Item>) = listed.into_iter().partition(|i| is_soon(i));
    let month = now.start.strftime("%B");
    let (before, after) = match now.next_pay.filter(|_| now.by_pay) {
        Some(day) if day >= today => (
            format!("Before payday, {}", day.strftime("%b %-d")),
            "After payday".to_owned(),
        ),
        _ if now.by_pay => ("Before payday".into(), "After payday".into()),
        _ => (
            format!("Still to come in {month}"),
            format!("After {month}"),
        ),
    };
    let group = |id, title, sum, items: Vec<&'a Item>| Group {
        id,
        title,
        sum,
        rows: items
            .into_iter()
            .map(|i| Row::new(i, now, today, open))
            .collect(),
    };
    let mut all = vec![
        group("before", before, Some(now.money(now.still_due())), soon),
        group("after", after, None, later),
        group("not-counted", "Not counted".into(), None, others),
    ];
    all.retain(|group| !group.rows.is_empty());
    all
}

pub async fn page(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Query(asked): Query<Asked>,
) -> Result {
    let today = today();
    let items = recurring::load(&app.db).await?;
    let plan = Plan::load(&app.db, today).await?;
    let now = plan.now();
    let of = |state| items.iter().filter(move |i| i.state == state);
    // The plan shows a payment for a loan next to its loan.
    let active = of(Status::Active).filter(|i| i.loan.is_none());
    let active: Vec<&Item> = active.collect();
    let news = items
        .iter()
        .flat_map(|i| i.flags(today).into_iter().map(move |f| (i, f)));
    let history = recurring::oldest(&app.db).await?;
    let history = history.map(|d| crate::cycles::days_between(d, today));
    let cost = recurring::cost(&items);
    let currency = cost.as_ref().map(|c| c.a_month.currency);
    render(Page {
        shell: Shell::load(&app, &headers, csrf).await?,
        today,
        fresh: items.iter().any(|i| i.is_active() && !i.decided),
        days: coming(&active, today, plan.coming_pay(), currency),
        groups: groups(
            &active,
            of(Status::Dismissed).collect(),
            &now,
            today,
            asked.open.parse().ok(),
        ),
        unsure: of(Status::Unsure).collect(),
        cancelled: of(Status::Cancelled).collect(),
        news: news.collect(),
        cost,
        has_accounts: history.is_some(),
        history: history.filter(|days| *days < 380),
        is_empty: items.is_empty(),
    })
}

/// Where this page was before.
pub async fn moved() -> Redirect {
    Redirect::permanent(PAGE)
}

pub async fn moved_one(Path(id): Path<String>) -> Redirect {
    let id = id.parse::<i64>().ok();
    Redirect::permanent(&id.map_or(PAGE.into(), |id| format!("{PAGE}/{id}")))
}

pub async fn confirm(State(app): AppState) -> Result {
    recurring::confirm(&app.db).await?;
    Ok(Redirect::to(PAGE).into_response())
}

#[derive(Deserialize)]
pub struct Seen {
    /// One, or several with commas.
    id: String,
    flag: String,
    #[serde(default)]
    day: String,
}

pub async fn seen(State(app): AppState, Form(form): Form<Seen>) -> Result {
    for id in form.id.split(',').filter_map(|id| id.parse().ok()) {
        recurring::mark_seen(&app.db, id, &form.flag, &form.day).await?;
    }
    Ok(Redirect::to(PAGE).into_response())
}

/// A switch in the details of one.
#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Switch {
    /// Only one of these is there, and only if it's on.
    tracked: Option<String>,
    remind: Option<String>,
    /// The page whose details stay open: "plan", or anything else for this one.
    stay: String,
    /// On Plan: the day of the payment, and the first day of the period.
    day: String,
    from: String,
}

impl Switch {
    /// Back to where it was, with the same details open.
    fn back(&self, id: i64) -> Response {
        let place = (self.day.parse::<Date>(), self.from.parse::<Date>());
        let page = match place {
            (Ok(day), Ok(from)) if self.stay == "plan" => {
                format!("/plan?from={from}&bill={id}-{day}#bill-{id}-{day}")
            }
            _ => format!("{PAGE}?open={id}#item-{id}"),
        };
        Redirect::to(&page).into_response()
    }
}

pub async fn track(State(app): AppState, Path(id): Path<i64>, Form(form): Form<Switch>) -> Result {
    recurring::track(&app.db, id, form.tracked.is_some()).await?;
    if form.stay.is_empty() {
        return Ok(Redirect::to(PAGE).into_response());
    }
    Ok(form.back(id))
}

pub async fn remind(State(app): AppState, Path(id): Path<i64>, Form(form): Form<Switch>) -> Result {
    recurring::remind(&app.db, id, form.remind.is_some()).await?;
    Ok(form.back(id))
}

pub async fn cancel(State(app): AppState, Path(id): Path<i64>) -> Result {
    recurring::cancel(&app.db, id, today()).await?;
    Ok(Redirect::to(PAGE).into_response())
}

pub async fn delete(State(app): AppState, Path(id): Path<i64>) -> Result {
    recurring::delete(&app.db, id).await?;
    Ok(Redirect::to(PAGE).into_response())
}

/// The form for adding one or changing its details, as it was typed.
#[derive(Deserialize, Default, Clone)]
#[serde(default)]
pub struct Fields {
    name: String,
    kind: String,
    every: String,
    amount: String,
    next: String,
    account: String,
    payee: String,
    service: String,
    owner: String,
    category: String,
    trial: String,
    url: String,
    notes: String,
}

#[derive(Default)]
struct Problems {
    name: Option<&'static str>,
    amount: Option<&'static str>,
    next: Option<&'static str>,
    trial: Option<&'static str>,
    url: Option<&'static str>,
    notes: Option<&'static str>,
}

impl Problems {
    fn any(&self) -> bool {
        let all = [
            self.name,
            self.amount,
            self.next,
            self.trial,
            self.url,
            self.notes,
        ];
        all.iter().any(Option::is_some)
    }
}

#[derive(Template)]
#[template(path = "recurring_item.html")]
struct Detail {
    shell: Shell,
    today: Date,
    item: Option<Item>,
    fields: Fields,
    problems: Problems,
    accounts: Vec<Listed>,
    categories: Vec<Category>,
    services: Vec<(&'static str, &'static str)>,
}

async fn show(
    app: &App,
    headers: &HeaderMap,
    csrf: String,
    id: Option<i64>,
    typed: Option<(Fields, Problems)>,
) -> Result {
    let mut items = recurring::load(&app.db).await?;
    let item = match id {
        None => None,
        Some(id) => match items.iter().position(|i| i.id == id) {
            Some(place) => Some(items.remove(place)),
            None => return Ok(pages::not_found().await),
        },
    };
    let has_problems = typed.is_some();
    let (fields, problems) = typed.unwrap_or_else(|| {
        let fields = item.as_ref().map(current).unwrap_or_else(|| Fields {
            every: "month".into(),
            ..Default::default()
        });
        (fields, Problems::default())
    });
    let page = Detail {
        shell: Shell::load(app, headers, csrf).await?,
        today: today(),
        item,
        fields,
        problems,
        accounts: accounts::list(&app.db).await?,
        categories: categories::all(&app.db).await?,
        services: SERVICES.iter().map(|s| (s.0, s.1)).collect(),
    };
    if has_problems {
        render_with_problems(page)
    } else {
        render(page)
    }
}

/// The form as it is before anyone types.
fn current(item: &Item) -> Fields {
    let day = |d: Option<Date>| d.map(|d| d.to_string()).unwrap_or_default();
    let id = |id: Option<i64>| id.map(|id| id.to_string()).unwrap_or_default();
    Fields {
        name: item.name.clone(),
        kind: item.kind.name().into(),
        every: item.every.name().into(),
        amount: crate::ui::plain(item.amount()),
        next: day(item.next(today())),
        account: id(item.account.as_ref().map(|a| a.0)),
        payee: String::new(),
        service: item.service.unwrap_or("other").into(),
        owner: id(item.owner.as_ref().map(|o| o.0)),
        category: id(item.category.as_ref().map(|c| c.id)),
        trial: day(item.trial_ends),
        url: item.cancel_url.clone().unwrap_or_default(),
        notes: item.notes.clone().unwrap_or_default(),
    }
}

pub async fn new_page(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
) -> Result {
    show(&app, &headers, csrf, None, None).await
}

pub async fn detail(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result {
    show(&app, &headers, csrf, Some(id), None).await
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
    let items = recurring::load(&app.db).await?;
    let item = items.iter().find(|i| Some(i.id) == id);
    if id.is_some() && item.is_none() {
        return Ok(pages::not_found().await);
    }
    let accounts = accounts::list(&app.db).await?;
    let account = accounts
        .iter()
        .find(|a| Some(a.id) == fields.account.parse().ok());
    let currency = match (item, account) {
        (Some(item), _) => item.currency,
        (None, Some(account)) => account.currency,
        (None, None) => accounts.first().map_or(Currency::USD, |a| a.currency),
    };
    let has_charges = item.is_some_and(|i| !i.charges.is_empty());
    let mut problems = Problems::default();
    let name = fields.name.trim();
    if name.is_empty() || name.chars().count() > 60 {
        problems.name = Some("Enter a name of up to 60 characters.");
    }
    let mut amount = None;
    if !has_charges {
        amount = typed_amount(&fields.amount, currency).filter(|m| m.minor > 0);
        if amount.is_none() {
            problems.amount = Some("Enter what it costs, such as 9.99.");
        }
    }
    let day = |text: &str, problem: &mut Option<&'static str>| {
        let text = text.trim();
        let day: Option<Date> = text.parse().ok();
        let far = |d: Date| (d.year() - today().year()).abs() > 20;
        if !text.is_empty() && day.is_none_or(far) {
            *problem = Some("Enter a day such as 2027-01-31.");
        }
        day
    };
    let next_day = day(&fields.next, &mut problems.next);
    let trial_ends = day(&fields.trial, &mut problems.trial);
    let link = fields.url.trim();
    if !link.is_empty() {
        let is_web = url::Url::parse(link)
            .is_ok_and(|u| matches!(u.scheme(), "https" | "http") && u.has_host());
        if !is_web || link.len() > 500 {
            problems.url = Some("Enter a web address that starts with https://.");
        }
    }
    let notes = fields.notes.trim();
    if notes.chars().count() > 2000 {
        problems.notes = Some("Use 2,000 characters or fewer.");
    }
    if problems.any() {
        return show(app, headers, csrf, id, Some((fields, problems))).await;
    }

    let category = fields.category.parse::<i64>().ok();
    let known = categories::all(&app.db).await?;
    let category = category.filter(|c| known.iter().any(|k| k.id == *c));
    let before = item.and_then(|i| i.category.as_ref()).map(|c| c.id);
    let payee = match fields.payee.trim() {
        "" => name,
        payee => payee,
    };
    let payee: String = payee.chars().take(100).collect();
    let text = |text: &str| (!text.is_empty()).then(|| text.to_owned());
    let guess = item.and_then(|i| i.service).unwrap_or("other");
    let details = Details {
        name: name.to_owned(),
        kind: Kind::from_name(&fields.kind).unwrap_or(Kind::Subscription),
        every: Every::from_name(&fields.every).unwrap_or(Every::Month),
        amount,
        next_day: next_day.filter(|_| !has_charges),
        account_id: account.map(|a| a.id),
        // Left as a guess for as long as it's right.
        service: Some(fields.service.clone())
            .filter(|s| !s.is_empty() && (item.is_none() || s != guess || guess == "other")),
        owner_id: fields.owner.parse().ok(),
        category_id: category.filter(|_| category != before || !has_charges),
        trial_ends,
        cancel_url: text(link),
        notes: text(notes),
    };
    let rule = match item {
        Some(item) => item.rule_text().map(str::to_owned),
        None => Some(payee.clone()).filter(|p| p.chars().count() > 1),
    };
    let saved = recurring::save(&app.db, id, &details, &payee).await?;
    // A new category also goes to its charges, now and later.
    if let (Some(category), Some(rule)) = (category.filter(|_| category != before), rule) {
        categories::add_rule(&app.db, &rule, category).await?;
    }
    Ok(Redirect::to(&format!("{PAGE}/{saved}")).into_response())
}

impl Detail {
    /// The bank knows better than a person what it costs.
    fn has_charges(&self) -> bool {
        self.item.as_ref().is_some_and(|i| !i.charges.is_empty())
    }

    fn a_year_ago(&self) -> Date {
        self.today.saturating_sub(1.years())
    }
}
