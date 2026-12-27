//! Subscriptions and bills.

use askama::Template;
use axum::{
    Extension, Form,
    extract::{Path, State},
    http::HeaderMap,
    response::{IntoResponse, Redirect},
};
use jiff::{ToSpan, civil::Date};
use serde::Deserialize;

use super::{
    App, AppState, Csrf, Result, Token,
    pages::{self, Shell, today},
    render, render_with_problems,
};
use crate::{
    accounts::{self, Listed},
    categories::{self, Category},
    cycles::Every,
    money::{Currency, Money},
    recurring::{self, Cost, Details, Flag, Item, Kind, Overlap, SERVICES, State as Status},
};

const PAGE: &str = "/subscriptions";

struct Section<'a> {
    title: &'static str,
    kind: Kind,
    items: Vec<&'a Item>,
}

impl Section<'_> {
    fn is_bills(&self) -> bool {
        self.kind == Kind::Bill
    }
}

struct Day {
    date: Date,
    due: Vec<(String, String)>,
}

impl Day {
    /// "31", or "Jan 1" when the month changes.
    fn label(&self) -> String {
        let style = if self.date.day() == 1 {
            "%b %-d"
        } else {
            "%-d"
        };
        self.date.strftime(style).to_string()
    }
}

#[derive(Template)]
#[template(path = "subscriptions.html")]
struct Subscriptions<'a> {
    shell: Shell,
    today: Date,
    /// Whether some were found that nobody has looked at yet.
    fresh: bool,
    sections: Vec<Section<'a>>,
    unsure: Vec<&'a Item>,
    cancelled: Vec<&'a Item>,
    news: Vec<(&'a Item, Flag)>,
    overlaps: Vec<Overlap<'a>>,
    cost: Option<Cost>,
    bills: Option<Cost>,
    weeks: Vec<Day>,
    /// How many days of history there are, if that's too short to find yearly ones.
    history: Option<i64>,
    has_accounts: bool,
}

pub async fn page(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
) -> Result {
    let today = today();
    let items = recurring::load(&app.db).await?;
    let of = |state| items.iter().filter(move |i| i.state == state);
    let section = |title, kind| {
        let mut mine: Vec<&Item> = of(Status::Active).filter(|i| i.kind == kind).collect();
        // The most expensive first, and what was switched off last.
        mine.sort_by_key(|i| -i.a_year().minor);
        mine.extend(of(Status::Dismissed).filter(|i| i.kind == kind));
        Section {
            title,
            kind,
            items: mine,
        }
    };
    let sections = [
        section("Subscriptions", Kind::Subscription),
        section("Bills", Kind::Bill),
    ];
    let news = items
        .iter()
        .flat_map(|i| i.flags(today).into_iter().map(move |f| (i, f)));
    let days = recurring::five_weeks(today);
    let end = days[days.len() - 1];
    let due: Vec<(Date, &Item)> = items
        .iter()
        .flat_map(|i| i.due(today, end).into_iter().map(move |d| (d, i)))
        .collect();
    let weeks = days.into_iter().map(|date| Day {
        date,
        due: due
            .iter()
            .filter(|(d, _)| *d == date)
            .map(|(_, i)| (i.look().to_owned(), i.name.clone()))
            .collect(),
    });
    let history = recurring::oldest(&app.db).await?;
    let history = history.map(|d| crate::cycles::days_between(d, today));
    render(Subscriptions {
        shell: Shell::load(&app, &headers, csrf).await?,
        today,
        fresh: items.iter().any(|i| i.is_active() && !i.decided),
        sections: sections
            .into_iter()
            .filter(|s| !s.items.is_empty())
            .collect(),
        unsure: of(Status::Unsure).collect(),
        cancelled: of(Status::Cancelled).collect(),
        news: news.collect(),
        overlaps: recurring::overlaps(&items),
        cost: recurring::cost(&items, Kind::Subscription),
        bills: recurring::cost(&items, Kind::Bill),
        weeks: weeks.collect(),
        has_accounts: history.is_some(),
        history: history.filter(|days| *days < 380),
    })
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
    #[serde(default)]
    back: String,
}

pub async fn seen(State(app): AppState, Form(form): Form<Seen>) -> Result {
    for id in form.id.split(',').filter_map(|id| id.parse().ok()) {
        recurring::mark_seen(&app.db, id, &form.flag, &form.day).await?;
    }
    let back = if form.back == "home" { "/" } else { PAGE };
    Ok(Redirect::to(back).into_response())
}

#[derive(Deserialize)]
pub struct Track {
    /// A switch, so it's missing when it's off.
    tracked: Option<String>,
}

pub async fn track(State(app): AppState, Path(id): Path<i64>, Form(form): Form<Track>) -> Result {
    recurring::track(&app.db, id, form.tracked.is_some()).await?;
    Ok(Redirect::to(PAGE).into_response())
}

pub async fn cancel(State(app): AppState, Path(id): Path<i64>) -> Result {
    recurring::cancel(&app.db, id, today()).await?;
    Ok(Redirect::to(&format!("{PAGE}/{id}")).into_response())
}

#[derive(Deserialize)]
pub struct Merge {
    into: i64,
}

pub async fn merge(State(app): AppState, Path(id): Path<i64>, Form(form): Form<Merge>) -> Result {
    if !recurring::merge(&app.db, id, form.into).await? {
        return Ok(pages::stale_form());
    }
    Ok(Redirect::to(&format!("{PAGE}/{}", form.into)).into_response())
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
#[template(path = "subscription.html")]
struct Detail {
    shell: Shell,
    today: Date,
    item: Option<Item>,
    /// Others that this one could be the same as.
    others: Vec<(i64, String)>,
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
    let others = items
        .iter()
        .filter(|o| item.as_ref().is_some_and(|i| i.currency == o.currency))
        .map(|o| {
            (
                o.id,
                format!("{}, {} {}", o.name, o.price(), o.every.unit()),
            )
        })
        .collect();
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
        others,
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
        amount: plain(item.amount()),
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

/// "9.99", for a field.
fn plain(money: Money) -> String {
    let text = money.to_string();
    text.chars()
        .filter(|c| c.is_ascii_digit() || *c == '.')
        .collect()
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
        let text = fields.amount.trim().replace(['$', ','], "");
        amount = Money::parse(&text, currency).ok().filter(|m| m.minor > 0);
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
