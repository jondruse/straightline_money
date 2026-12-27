//! The accounts page with net worth, and connecting banks.

use std::collections::HashMap;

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
    render, render_with_problems,
};
use crate::{
    accounts::{self, Kind, Listed},
    cycles::days_between,
    money::{Currency, Money},
    months,
    sync::{self, Outcome, Problem, Status},
    ui,
    worth::{self, Account, GROUPS},
};

const PAGE: &str = "/accounts";
const SIMPLEFIN: &str = "https://bridge.simplefin.org";

/// How many months the chart of net worth shows, how many the details of an account show, and
/// how tall their drawings are.
const MONTHS: i64 = 12;
const BARS: usize = 6;
const HEIGHT: f64 = 230.0;
const BAR_HEIGHT: i64 = 78;
/// So that people can see a small one next to a large one.
const LEAST_HEIGHT: i64 = 4;
/// A balance that is older than this gets its day next to it.
const OLD_DAYS: i64 = 3;

/// What an account held at the end of a month.
struct Bar {
    amount: String,
    when: String,
    height: i64,
}

struct Row {
    a: Listed,
    /// "First Prairie Bank", or "By hand, $140,000 of it is yours"
    words: String,
    bars: Vec<Bar>,
    /// What the field for today's balance has in it.
    balance: String,
    is_open: bool,
    trouble: Option<Trouble>,
}

impl Row {
    fn new(a: Listed, held: Option<&Account>, owed: Option<i64>, today: Date) -> Self {
        let old = held.and_then(Account::balance_day).filter(|_| a.connected);
        let old = old.filter(|day| days_between(*day, today) > OLD_DAYS);
        let yours = a.balance.zip(owed).map(|(b, owed)| b.minor - owed);
        let source = match &a.institution {
            Some(bank) if a.connected => bank.clone(),
            Some(bank) => format!("{bank}, not synced"),
            None if a.connected => "SimpleFIN".into(),
            None if a.transactions > 0 => "From a file".into(),
            None => "By hand".into(),
        };
        let words = match (old, yours) {
            _ if !a.tracked => "Not counted".into(),
            (Some(day), _) => format!("{source}, from {}", ui::short_day(day)),
            (_, Some(yours)) if yours > 0 => {
                let yours = ui::whole(Money::new(yours, a.currency));
                format!("{source}, {yours} of it is yours")
            }
            _ => source,
        };
        // People type what they owe without a minus.
        let balance = a.balance.map_or(String::new(), |b| {
            let is_odd = b.minor != 0 && (b.minor < 0) != a.kind.is_debt();
            format!("{}{}", if is_odd { "-" } else { "" }, ui::plain(b))
        });
        Self {
            words,
            bars: held.map(|h| bars(h, today)).unwrap_or_default(),
            balance,
            is_open: false,
            trouble: None,
            a,
        }
    }

    fn bar_words(&self) -> String {
        match self.bars.len() {
            1 => "This month".into(),
            count => format!("Last {count} months"),
        }
    }

    fn problem(&self, field: Field) -> Option<&'static str> {
        let mine = self.trouble.as_ref().filter(|t| t.field == field);
        mine.map(|t| t.words)
    }

    /// What people typed, if something is wrong with it.
    fn typed(&self, field: Field) -> &str {
        match self.trouble.as_ref().filter(|t| t.field == field) {
            Some(trouble) => &trouble.typed,
            None if field == Field::Name => &self.a.name,
            None => &self.balance,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Name,
    Balance,
}

/// Something that people typed in the details of an account, and what is wrong with it.
pub struct Trouble {
    pub account: i64,
    pub field: Field,
    pub typed: String,
    pub words: &'static str,
}

/// The last days of the months up to this one, from the first one with something in it.
fn ends(since: Date, today: Date, most: i64) -> Vec<Date> {
    let this = months::first(today);
    let first = months::first(since).max(this.saturating_sub((most - 1).months()));
    let all = (0..).map(|n| first.saturating_add(n.months()));
    all.take_while(|month| *month <= this)
        .map(|month| month.last_of_month().min(today))
        .collect()
}

fn bars(held: &Account, today: Date) -> Vec<Bar> {
    let Some(since) = held.since() else {
        return Vec::new();
    };
    let is_debt = held.kind.is_debt();
    let on = |day: &Date| {
        let minor = held.on(*day).unwrap_or(0);
        (*day, if is_debt { -minor } else { minor })
    };
    let all: Vec<(Date, i64)> = ends(since, today, BARS as i64).iter().map(on).collect();
    let most = all.iter().map(|(_, minor)| *minor).max().unwrap_or(0);
    let bar = |(day, minor): &(Date, i64)| {
        let part = i128::from((*minor).max(0)) * i128::from(BAR_HEIGHT) / i128::from(most.max(1));
        Bar {
            amount: ui::short(Money::new(*minor, held.currency)),
            when: day.strftime("%b").to_string(),
            height: i64::try_from(part).unwrap_or(BAR_HEIGHT).max(LEAST_HEIGHT),
        }
    };
    all.iter().map(bar).collect()
}

/// Accounts of similar kinds, with their total.
struct Group {
    /// For the address, such as "group-0".
    id: String,
    name: &'static str,
    total: Option<Money>,
    rows: Vec<Row>,
}

fn groups(all: Vec<Row>) -> Vec<Group> {
    let mut groups: Vec<Group> = GROUPS
        .iter()
        .enumerate()
        .map(|(place, (name, _))| Group {
            id: format!("group-{place}"),
            name,
            total: None,
            rows: Vec::new(),
        })
        .collect();
    for row in all {
        groups[worth::group(row.a.kind)].rows.push(row);
    }
    for group in &mut groups {
        let counted = group.rows.iter().filter(|r| r.a.tracked);
        let mut amounts = counted.filter_map(|r| r.a.balance);
        // Accounts in different currencies have no total.
        group.total = amounts
            .next()
            .and_then(|first| amounts.try_fold(first, |sum, b| sum.checked_add(b).ok()));
    }
    groups.retain(|g| !g.rows.is_empty());
    groups
}

struct Month {
    label: String,
    amount: String,
    is_now: bool,
}

/// Words in the chart, about the largest change that a person entered.
struct Tag {
    /// From the left, in percent, and a few pixels more.
    x: String,
    dx: i32,
    y: String,
    anchor: &'static str,
    title: String,
    words: String,
}

/// Net worth at the end of each month. Each month is 100 wide, and stretches with the page.
struct Chart {
    width: usize,
    line: String,
    area: String,
    /// How far down zero is, if some months are below it.
    zero: Option<String>,
    months: Vec<Month>,
    tag: Option<Tag>,
}

struct Worth {
    net: Money,
    own: Money,
    owe: Money,
    /// "Up $3,121 since November"
    change: Option<String>,
    chart: Option<Chart>,
}

impl Worth {
    /// Nothing if no balance is known.
    fn new(
        all: &[Account],
        names: &[(i64, String)],
        currency: Currency,
        today: Date,
    ) -> Option<Self> {
        let since = worth::since(all, currency)?;
        let days = ends(since, today, MONTHS);
        let totals: Vec<i64> = days
            .iter()
            .map(|day| worth::total(all, currency, *day).minor)
            .collect();
        let counted = all.iter().filter(|a| a.tracked && a.currency == currency);
        let sum = |own: bool| {
            let held = counted.clone().filter_map(|a| a.on(today));
            let part = held.filter(|minor| (*minor > 0) == own);
            Money::new(part.fold(0, i64::saturating_add).saturating_abs(), currency)
        };
        let net = Money::new(*totals.last()?, currency);
        let before = totals.len().checked_sub(2).map(|n| (days[n], totals[n]));
        let change = before.map(|(day, minor)| {
            let month = day.strftime("%B");
            let change = net.minor.saturating_sub(minor);
            let size = ui::whole(Money::new(change.saturating_abs(), currency));
            match change {
                0 => format!("The same as at the end of {month}"),
                1.. => format!("Up {size} since {month}"),
                _ => format!("Down {size} since {month}"),
            }
        });
        Some(Self {
            net,
            own: sum(true),
            owe: sum(false),
            change,
            chart: (days.len() > 1).then(|| Chart::new(&days, &totals, currency, counted, names)),
        })
    }
}

impl Chart {
    fn new<'a>(
        days: &[Date],
        totals: &[i64],
        currency: Currency,
        counted: impl Iterator<Item = &'a Account>,
        names: &[(i64, String)],
    ) -> Self {
        // The room above the highest one and below the lowest one.
        let most = totals.iter().fold(0, |m, t| m.max(*t)) as f64 * 1.08;
        let least = totals.iter().fold(0, |m, t| m.min(*t)) as f64 * 1.08;
        let size = (most - least).max(1.0);
        let down = |minor: i64| (most - minor as f64) / size * HEIGHT;
        let mut line = String::new();
        for (place, total) in totals.iter().enumerate() {
            let step = if place == 0 { "M0 " } else { "V" };
            line += &format!("{step}{:.1}H{}", down(*total), (place + 1) * 100);
        }
        let last = days.len() - 1;
        let month = |(place, (day, total)): (usize, (&Date, &i64))| Month {
            label: match place {
                _ if place == last => "Now".into(),
                _ if day.month() == 1 => day.strftime("%b %Y").to_string(),
                _ => day.strftime("%b").to_string(),
            },
            amount: ui::short(Money::new(*total, currency)),
            is_now: place == last,
        };
        Self {
            width: days.len() * 100,
            area: format!("{line}V{:.1}H0Z", down(0)),
            line,
            zero: (least < 0.0).then(|| format!("{:.1}", down(0))),
            months: days.iter().zip(totals).enumerate().map(month).collect(),
            tag: Self::tag(days, totals, down, counted, names),
        }
    }

    /// The largest change of what a house or a car is worth, so that people know where the
    /// step comes from.
    fn tag<'a>(
        days: &[Date],
        totals: &[i64],
        down: impl Fn(i64) -> f64,
        counted: impl Iterator<Item = &'a Account>,
        names: &[(i64, String)],
    ) -> Option<Tag> {
        let mut changes = Vec::new();
        for account in counted.filter(|a| a.kind == Kind::Property) {
            let on_file = account.on_file();
            for pair in on_file.windows(2) {
                let change = pair[0].1.minor.saturating_sub(pair[1].1.minor);
                changes.push((change, pair[0].0, account));
            }
        }
        changes.retain(|(change, day, _)| *change != 0 && *day >= months::first(days[0]));
        let (change, day, account) = changes.into_iter().max_by_key(|c| c.0.saturating_abs())?;
        let place = days.iter().position(|end| day <= *end)?;
        let name = &names.iter().find(|(id, _)| *id == account.id)?.1;
        let is_late = place + 2 >= days.len();
        // The words are longer than one month, so they go below the lowest line near them.
        let near = &totals[if is_late {
            place.saturating_sub(1)
        } else {
            place
        }..];
        let y = near.iter().take(3).map(|t| down(*t)).fold(0.0, f64::max) + 26.0;
        let size = ui::whole(Money::new(change.saturating_abs(), account.currency));
        let more = if change > 0 { "more" } else { "less" };
        (y + 26.0 < down(0)).then(|| Tag {
            x: format!(
                "{:.2}%",
                (place + usize::from(is_late)) as f64 * 100.0 / days.len() as f64
            ),
            dx: if is_late { -14 } else { 14 },
            y: format!("{y:.1}"),
            anchor: if is_late { "end" } else { "start" },
            title: format!("{name} value updated"),
            words: format!("{size} {more}, in {}", day.strftime("%B")),
        })
    }
}

#[derive(Template)]
#[template(path = "accounts.html")]
struct AccountsPage {
    shell: Shell,
    groups: Vec<Group>,
    worth: Option<Worth>,
    /// Accounts without a balance, by ID and name.
    unknown: Vec<(i64, String)>,
    /// How many accounts are in other currencies, which can't be added up with the rest.
    left_out: usize,
    connections: Vec<Status>,
    /// Accounts from files that a synced one could be the same as.
    from_files: Vec<(i64, String)>,
    /// Synced accounts that people deleted.
    deleted: Vec<(String, String)>,
    key_file: String,
    news: News,
    simplefin: &'static str,
}

impl AccountsPage {
    fn has_issue(&self) -> bool {
        let mut all = self.connections.iter();
        all.any(|c| c.problem.is_some() || c.banks.iter().any(|b| b.needs_sign_in))
    }
}

/// What just happened, for a message at the top.
#[derive(Deserialize, Default)]
#[serde(default)]
pub struct News {
    /// How many accounts a new connection brought.
    found: Option<usize>,
    checked: Option<String>,
    /// The account whose details are open.
    open: String,
}

pub async fn page(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Query(news): Query<News>,
) -> Result {
    show(&app, &headers, csrf, news, None).await
}

/// The page, with what is wrong with something that a person typed there.
pub async fn show(
    app: &App,
    headers: &HeaderMap,
    csrf: String,
    news: News,
    trouble: Option<Trouble>,
) -> Result {
    let today = today();
    let all = accounts::list_all(&app.db).await?;
    let held = worth::load(&app.db).await?;
    let currency = accounts::main_currency(&app.db).await?;
    let names: Vec<(i64, String)> = all.iter().map(|a| (a.id, a.name.clone())).collect();
    let counted = || all.iter().filter(|a| a.tracked);
    let unknown = counted().filter(|a| a.balance.is_none());
    let unknown = unknown.map(|a| (a.id, a.name.clone())).collect();
    let left_out = counted().filter(|a| a.currency != currency && a.balance.is_some());
    let left_out = left_out.count();
    // What people owe on each property.
    let mut owed: HashMap<i64, i64> = HashMap::new();
    for loan in counted() {
        if let (Some(home), Some(balance)) = (loan.property, loan.balance) {
            *owed.entry(home).or_default() -= balance.minor;
        }
    }
    let open = match &trouble {
        Some(trouble) => Some(trouble.account),
        None => news.open.parse().ok(),
    };
    let has_trouble = trouble.is_some();
    let mut rows: Vec<Row> = all
        .into_iter()
        .map(|a| {
            let (mine, owed) = (held.iter().find(|h| h.id == a.id), owed.get(&a.id).copied());
            Row::new(a, mine, owed, today)
        })
        .collect();
    if let Some(row) = rows.iter_mut().find(|r| Some(r.a.id) == open) {
        row.is_open = true;
        row.trouble = trouble;
    }
    let page = AccountsPage {
        shell: Shell::load(app, headers, csrf).await?,
        worth: Worth::new(&held, &names, currency, today),
        groups: groups(rows),
        unknown,
        left_out,
        connections: sync::statuses(&app.db).await?,
        from_files: accounts::from_files(&app.db).await?,
        deleted: accounts::deleted(&app.db).await?,
        key_file: app.config.key_file.display().to_string(),
        news,
        simplefin: SIMPLEFIN,
    };
    if has_trouble {
        render_with_problems(page)
    } else {
        render(page)
    }
}

/// Net worth had its own page before. This isn't permanent, so that browsers don't remember it
/// if the page comes back.
pub async fn moved() -> Redirect {
    Redirect::temporary(PAGE)
}

/// Back to the list, with the details of one account open.
pub fn back_to(id: i64) -> Response {
    Redirect::to(&format!("{PAGE}?open={id}#item-{id}")).into_response()
}

#[derive(Deserialize)]
pub struct Change {
    kind: String,
    /// A switch, so it's missing when it's off.
    tracked: Option<String>,
}

pub async fn change(State(app): AppState, Path(id): Path<i64>, Form(form): Form<Change>) -> Result {
    let Some(kind) = Kind::from_name(&form.kind) else {
        return Ok(pages::stale_form());
    };
    accounts::change(&app.db, id, kind, form.tracked.is_some()).await?;
    Ok(back_to(id))
}

#[derive(Deserialize)]
pub struct Merge {
    into: i64,
}

pub async fn merge(State(app): AppState, Path(id): Path<i64>, Form(form): Form<Merge>) -> Result {
    if !sync::merge(&app.db, id, form.into).await? {
        return Ok(pages::stale_form());
    }
    Ok(Redirect::to(PAGE).into_response())
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum TokenStatus {
    #[default]
    Empty,
    Good,
    Bad,
}

#[derive(Template)]
#[template(path = "connect.html")]
struct ConnectPage {
    shell: Shell,
    token: String,
    token_status: TokenStatus,
    problem: Option<Problem>,
    replace: Option<i64>,
    simplefin: &'static str,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Connect {
    token: String,
    /// The connection that this is a new token for.
    replace: Option<i64>,
}

pub async fn connect_page(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Query(Connect { replace, .. }): Query<Connect>,
) -> Result {
    render(ConnectPage {
        shell: Shell::load(&app, &headers, csrf).await?,
        token: String::new(),
        token_status: TokenStatus::Empty,
        problem: None,
        replace,
        simplefin: SIMPLEFIN,
    })
}

#[derive(Template)]
#[template(path = "_token_status.html")]
struct TokenBadge {
    token_status: TokenStatus,
}

fn check(app: &App, token: &str) -> TokenStatus {
    if token.trim().is_empty() {
        TokenStatus::Empty
    } else if app.syncer.read_token(token).is_some() {
        TokenStatus::Good
    } else {
        TokenStatus::Bad
    }
}

pub async fn check_token(State(app): AppState, Form(form): Form<Connect>) -> Result {
    render(TokenBadge {
        token_status: check(&app, &form.token),
    })
}

pub async fn connect(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Form(form): Form<Connect>,
) -> Result {
    let problem = match app.syncer.read_token(&form.token) {
        None => None,
        Some(token) => {
            let (syncer, replace) = (app.syncer.clone(), form.replace);
            // On its own, so that closing the page can't lose what a used-up token gave.
            let work = tokio::spawn(async move {
                match syncer.connect(token, replace).await? {
                    Ok(id) => syncer.sync_now(id).await.map(Ok),
                    Err(problem) => Ok(Err(problem)),
                }
            });
            match work.await?? {
                Ok(outcome) => return Ok(after_sync(outcome)),
                Err(problem) => Some(problem),
            }
        }
    };
    let token_status = match check(&app, &form.token) {
        TokenStatus::Empty => TokenStatus::Bad,
        other => other,
    };
    render_with_problems(ConnectPage {
        shell: Shell::load(&app, &headers, csrf).await?,
        token: form.token,
        token_status,
        problem,
        replace: form.replace,
        simplefin: SIMPLEFIN,
    })
}

fn after_sync(outcome: Outcome) -> Response {
    let to = match outcome {
        Outcome::Done { new_accounts: 0 } => format!("{PAGE}?checked=done"),
        Outcome::Done { new_accounts } => format!("{PAGE}?found={new_accounts}"),
        Outcome::Failed(_) => format!("{PAGE}?checked=failed"),
        Outcome::TooSoon => format!("{PAGE}?checked=soon"),
        Outcome::Gone => PAGE.to_owned(),
    };
    Redirect::to(&to).into_response()
}

pub async fn sync_now(State(app): AppState, Path(id): Path<i64>) -> Result {
    let syncer = app.syncer.clone();
    let outcome = tokio::spawn(async move { syncer.sync_now(id).await }).await??;
    Ok(after_sync(outcome))
}

pub async fn disconnect(State(app): AppState, Path(id): Path<i64>) -> Result {
    sync::disconnect(&app.db, id).await?;
    Ok(Redirect::to(PAGE).into_response())
}
