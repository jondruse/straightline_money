//! Subscriptions and bills: which charges belong to them, what they cost, and what changed.
//!
//! `refresh` runs after every import. It finds new ones and assigns charges, and never changes
//! what a person decided. Everything else is worked out from the charges when it's shown.

use std::{
    borrow::Borrow,
    collections::{BTreeMap, HashMap, HashSet},
};

use anyhow::Result;
use jiff::{Timestamp, ToSpan, civil::Date, tz::TimeZone};
use sqlx::{FromRow, SqliteConnection, SqlitePool};

use crate::{
    categories,
    cycles::{self, Charge, Every, days_between},
    money::{Currency, Money},
    now,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Subscription,
    Bill,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Subscription => "subscription",
            Self::Bill => "bill",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        [Self::Subscription, Self::Bill]
            .into_iter()
            .find(|k| k.name() == name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Active,
    /// It may only be a habit, so it counts toward nothing until someone says.
    Unsure,
    Dismissed,
    Cancelled,
}

impl State {
    const ALL: [Self; 4] = [Self::Active, Self::Unsure, Self::Dismissed, Self::Cancelled];

    fn name(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Unsure => "unsure",
            Self::Dismissed => "dismissed",
            Self::Cancelled => "cancelled",
        }
    }
}

/// What a service offers: its name in the database, words for people, and well-known names.
/// Two of the same kind may be one too many.
pub const SERVICES: [(&str, &str, &[&str]); 6] = [
    (
        "video",
        "Video",
        &[
            "streambox",
            "netflix",
            "hulu",
            "disney",
            "hbo",
            "paramount",
            "peacock",
            "apple tv",
            "youtube premium",
            "crunchyroll",
            "starz",
            "prime video",
            "sling",
            "fubo",
        ],
    ),
    (
        "music",
        "Music",
        &[
            "tunewave",
            "spotify",
            "apple music",
            "tidal",
            "pandora",
            "deezer",
            "youtube music",
            "siriusxm",
            "audible",
        ],
    ),
    (
        "cloud",
        "Cloud storage",
        &[
            "cloud locker",
            "icloud",
            "dropbox",
            "google one",
            "google storage",
            "onedrive",
            "backblaze",
            "pcloud",
        ],
    ),
    (
        "news",
        "News",
        &[
            "news",
            "nytimes",
            "new york times",
            "washington post",
            "wsj",
            "wall street journal",
            "economist",
            "new yorker",
            "substack",
        ],
    ),
    (
        "games",
        "Games",
        &[
            "playport",
            "playstation",
            "xbox",
            "nintendo",
            "game pass",
            "ea play",
            "roblox",
        ],
    ),
    (
        "fitness",
        "Fitness",
        &[
            "gym", "fitness", "peloton", "strava", "crossfit", "yoga", "pilates", "ymca",
        ],
    ),
];

fn guess_service(name: &str) -> Option<&'static str> {
    let name = name.to_lowercase();
    let is_start = |at: usize| !name[..at].ends_with(char::is_alphanumeric);
    let has = |word: &&str| name.match_indices(*word).any(|(at, _)| is_start(at));
    SERVICES
        .iter()
        .find(|(_, _, words)| words.iter().any(has))
        .map(|s| s.0)
}

/// Categories where a different amount each time only means shopping.
const EVERYDAY: [&str; 3] = ["groceries", "gas", "transportation"];
const HOUSEHOLD: [&str; 4] = ["housing", "utilities", "insurance", "kids"];

fn guess_kind(name: &str, look: Option<&str>, varies: bool, cents: i64) -> Kind {
    const WORDS: [&str; 14] = [
        "electric",
        "energy",
        "power",
        "water",
        "sewer",
        "utilit",
        "internet",
        "wireless",
        "mortgage",
        "rent",
        "loan",
        "insurance",
        "tuition",
        "childcare",
    ];
    match look {
        Some("subscriptions" | "entertainment") => return Kind::Subscription,
        Some(look) if HOUSEHOLD.contains(&look) => return Kind::Bill,
        _ => {}
    }
    let name = name.to_lowercase();
    let is_bill = guess_service(&name).is_none()
        && (varies
            || cents >= 25_000
            || name
                .split_whitespace()
                .any(|w| WORDS.iter().any(|b| w.starts_with(b))));
    if is_bill {
        Kind::Bill
    } else {
        Kind::Subscription
    }
}

/// "STREAMBOX" is easier to read as "Streambox".
fn readable(payee: &str) -> String {
    if payee.chars().any(char::is_lowercase) {
        return payee.to_owned();
    }
    let word = |w: &str| {
        let mut letters = w.chars();
        let first: String = letters.next().into_iter().collect();
        first + &letters.as_str().to_lowercase()
    };
    let words: Vec<String> = payee.split_whitespace().map(word).collect();
    words.join(" ")
}

fn unreadable(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> sqlx::Error {
    sqlx::Error::Decode(error.into())
}

#[derive(FromRow)]
struct PayeeRow {
    recurring_id: i64,
    text: String,
    is_part: bool,
    account_id: Option<i64>,
    amount: Option<i64>,
}

/// A charge that nothing has claimed yet.
struct Loose {
    charge: Charge,
    currency: String,
    description: String,
    look: Option<String>,
}

/// Matches charges with subscriptions and bills, and finds new ones.
pub async fn refresh(db: &mut SqliteConnection) -> sqlx::Result<()> {
    type Row = (i64, String, i64, String, String, i64, Option<String>);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT t.id, t.day, -t.amount, t.currency, t.description, t.account_id, c.look
         FROM transactions t JOIN accounts a ON a.id = t.account_id
         LEFT JOIN categories c ON c.id = t.category_id
         WHERE t.amount < 0 AND t.gone_at IS NULL AND t.pending = 0 AND t.is_transfer = 0
             AND a.tracked = 1 AND a.kind NOT IN ('loan', 'mortgage', 'property')
             AND c.kind IS NOT 'income'
         ORDER BY t.day, t.id",
    )
    .fetch_all(&mut *db)
    .await?;
    let mut newest: HashMap<i64, Date> = HashMap::new();
    let mut loose = Vec::with_capacity(rows.len());
    for (id, day, cents, currency, description, account_id, look) in rows {
        let day: Date = day.parse().map_err(unreadable)?;
        newest.insert(account_id, day);
        loose.push(Loose {
            charge: Charge {
                id,
                day,
                cents,
                account_id,
            },
            currency,
            description,
            look,
        });
    }
    let mut owner: HashMap<i64, i64> = HashMap::new();
    let known = assign_known(db, &mut loose, &mut owner).await?;

    // What is left, by payee.
    let mut groups: BTreeMap<(String, String), Vec<Loose>> = BTreeMap::new();
    for one in loose {
        let text = categories::payee_stem(&one.description).to_lowercase();
        if !text.is_empty() {
            let key = (text, one.currency.clone());
            groups.entry(key).or_default().push(one);
        }
    }
    for ((text, currency), group) in groups {
        for (spec, found) in split(&text, group, &known) {
            let charges: Vec<Charge> = found.iter().map(|l| l.charge.clone()).collect();
            let Some(rhythm) = cycles::detect(&charges) else {
                continue;
            };
            let last = &found[found.len() - 1];
            let look = last.look.as_deref();
            let is_everyday = look.is_some_and(|l| EVERYDAY.contains(&l));
            // Something that ended long ago isn't worth mentioning.
            let over = rhythm.every.after(last.charge.day, 2);
            if (rhythm.varies && is_everyday) || newest[&last.charge.account_id] > over {
                continue;
            }
            let is_house = look.is_none_or(|l| HOUSEHOLD.contains(&l) || l == "subscriptions");
            let state = if rhythm.sure && (is_house || !rhythm.varies) {
                State::Active
            } else {
                State::Unsure
            };
            let name = readable(&categories::payee_stem(&last.description));
            let kind = guess_kind(&name, look, rhythm.varies, last.charge.cents);
            let id: i64 = sqlx::query_scalar(
                "INSERT INTO recurring (name, kind, state, every, currency, created_at)
                 VALUES (?, ?, ?, ?, ?, ?) RETURNING id",
            )
            .bind(name)
            .bind(kind.name())
            .bind(state.name())
            .bind(rhythm.every.name())
            .bind(&currency)
            .bind(now())
            .fetch_one(&mut *db)
            .await?;
            add_payee(db, id, &text, false, spec).await?;
            owner.extend(charges.iter().map(|c| (c.id, id)));
        }
    }

    let before: Vec<(i64, i64)> =
        sqlx::query_as("SELECT id, recurring_id FROM transactions WHERE recurring_id IS NOT NULL")
            .fetch_all(&mut *db)
            .await?;
    let before: HashMap<i64, i64> = before.into_iter().collect();
    let gone = before.keys().filter(|id| !owner.contains_key(id));
    let changes = gone.map(|id| (*id, None));
    let new = owner.iter().filter(|(id, to)| before.get(id) != Some(to));
    for (id, to) in changes.chain(new.map(|(id, to)| (*id, Some(*to)))) {
        sqlx::query("UPDATE transactions SET recurring_id = ? WHERE id = ?")
            .bind(to)
            .bind(id)
            .execute(&mut *db)
            .await?;
    }
    Ok(())
}

/// Gives known subscriptions and bills their charges, and takes those out of `loose`.
/// Updates or removes the ones that no person has decided about.
async fn assign_known(
    db: &mut SqliteConnection,
    loose: &mut Vec<Loose>,
    owner: &mut HashMap<i64, i64>,
) -> sqlx::Result<Vec<PayeeRow>> {
    let payees: Vec<PayeeRow> = sqlx::query_as(
        "SELECT recurring_id, text, is_part, account_id, amount FROM recurring_payees",
    )
    .fetch_all(&mut *db)
    .await?;
    let known: Vec<(i64, String, String, bool, String)> =
        sqlx::query_as("SELECT id, every, currency, decided, name FROM recurring")
            .fetch_all(&mut *db)
            .await?;
    // The most exact ones choose first.
    let rank = |id: i64| {
        let mine = payees.iter().filter(|p| p.recurring_id == id);
        mine.map(|p| (p.is_part, p.amount.is_some(), p.account_id.is_some()))
            .max()
    };
    let mut known: Vec<_> = known.into_iter().map(|k| (rank(k.0), k)).collect();
    known.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.0.cmp(&b.1.0)));
    for (_, (id, every, currency, decided, name)) in known {
        let every = Every::from_name(&every).ok_or_else(|| unreadable("unknown rhythm"))?;
        let fits = |one: &Loose| {
            let whole = one.description.to_lowercase();
            let stem = categories::payee_stem(&whole);
            one.currency == currency
                && payees.iter().any(|p| {
                    p.recurring_id == id
                        && (if p.is_part {
                            whole.contains(&p.text)
                        } else {
                            stem == p.text
                        })
                        && p.account_id.is_none_or(|a| a == one.charge.account_id)
                        && p.amount.is_none_or(|a| a == one.charge.cents)
                })
        };
        let mine: Vec<Charge> = loose
            .iter()
            .filter(|l| fits(l))
            .map(|l| l.charge.clone())
            .collect();
        let chain = cycles::chain(&mine, every);
        let mine: Vec<Charge> = chain.into_iter().map(|i| mine[i].clone()).collect();
        let look = mine.last().and_then(|last| {
            let mut all = loose.iter();
            all.find(|l| l.charge.id == last.id)?.look.clone()
        });
        if !decided {
            let rhythm = cycles::detect(&mine);
            let was_unsure: bool =
                sqlx::query_scalar("SELECT state = 'unsure' FROM recurring WHERE id = ?")
                    .bind(id)
                    .fetch_one(&mut *db)
                    .await?;
            if mine.is_empty() || (rhythm.is_none() && was_unsure) {
                sqlx::query("DELETE FROM recurring WHERE id = ?")
                    .bind(id)
                    .execute(&mut *db)
                    .await?;
                continue;
            }
            let varies = !cycles::is_steady(&mine, every);
            let cents = mine[mine.len() - 1].cents;
            let kind = guess_kind(&name, look.as_deref(), varies, cents);
            sqlx::query("UPDATE recurring SET kind = ? WHERE id = ? AND kind <> ?")
                .bind(kind.name())
                .bind(id)
                .bind(kind.name())
                .execute(&mut *db)
                .await?;
        }
        let ids: HashSet<i64> = mine.iter().map(|c| c.id).collect();
        owner.extend(ids.iter().map(|c| (*c, id)));
        loose.retain(|l| !ids.contains(&l.charge.id));
    }
    Ok(payees)
}

/// Which of a payee's charges, by account and amount.
type Spec = (Option<i64>, Option<i64>);

/// One payee can charge for several things. This finds the coarsest way to tell them apart
/// that leaves something regular.
fn split(text: &str, group: Vec<Loose>, known: &[PayeeRow]) -> Vec<(Spec, Vec<Loose>)> {
    let mine = || known.iter().filter(|p| !p.is_part && p.text == text);
    let regular = |all: &[&Loose]| {
        let charges: Vec<Charge> = all.iter().map(|l| l.charge.clone()).collect();
        cycles::detect(&charges)
    };
    let ways: &[fn(&Charge) -> Spec] = if mine().next().is_none() {
        &[
            |_| (None, None),
            |c| (Some(c.account_id), None),
            |c| (None, Some(c.cents)),
            |c| (Some(c.account_id), Some(c.cents)),
        ]
    } else {
        // The rest of a known payee, so only exact matches are safe.
        &[|c| (Some(c.account_id), Some(c.cents))]
    };
    let is_known = |spec: &Spec| {
        mine().any(|p| {
            p.account_id.is_some_and(|a| Some(a) == spec.0)
                && p.amount.is_none_or(|a| Some(a) == spec.1)
        })
    };
    for way in ways {
        let mut parts: BTreeMap<Spec, Vec<&Loose>> = BTreeMap::new();
        for one in &group {
            parts.entry(way(&one.charge)).or_default().push(one);
        }
        parts.retain(|spec, all| {
            // Anything finer than the whole payee has to be regular beyond doubt.
            let is_whole = *spec == (None, None);
            !is_known(spec) && regular(all).is_some_and(|r| is_whole || (r.sure && !r.varies))
        });
        if parts.is_empty() {
            continue;
        }
        let specs: Vec<Spec> = parts.into_keys().collect();
        let mut found: Vec<(Spec, Vec<Loose>)> =
            specs.into_iter().map(|s| (s, Vec::new())).collect();
        for one in group {
            let spec = way(&one.charge);
            if let Some((_, all)) = found.iter_mut().find(|(s, _)| *s == spec) {
                all.push(one);
            }
        }
        return found;
    }
    Vec::new()
}

async fn add_payee(
    db: &mut SqliteConnection,
    id: i64,
    text: &str,
    is_part: bool,
    (account_id, amount): Spec,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO recurring_payees (recurring_id, text, is_part, account_id, amount)
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(id)
    .bind(text)
    .bind(is_part)
    .bind(account_id)
    .bind(amount)
    .execute(db)
    .await?;
    Ok(())
}

/// A subscription or a bill, with its charges, oldest first.
pub struct Item {
    pub id: i64,
    pub name: String,
    pub kind: Kind,
    pub state: State,
    pub decided: bool,
    pub by_hand: bool,
    pub every: Every,
    pub currency: Currency,
    pub charges: Vec<Charge>,
    pub service: Option<&'static str>,
    /// The account that pays, and its name.
    pub account: Option<(i64, String)>,
    pub owner: Option<(i64, String)>,
    pub category: Option<categories::Category>,
    pub trial_ends: Option<Date>,
    pub cancelled_on: Option<Date>,
    pub cancel_url: Option<String>,
    pub notes: Option<String>,
    expected: Option<i64>,
    next_day: Option<Date>,
    /// The latest day that the paying account has news from, and the first.
    known_until: Option<Date>,
    known_since: Option<Date>,
    texts: Vec<String>,
    seen: Vec<(String, String)>,
}

/// Something to tell people about one of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flag {
    WentUp { from: i64, to: i64, day: Date },
    New { day: Date },
    Missed { day: Date },
    StillCharged { day: Date, cents: i64 },
    TrialEnds { day: Date },
    Renews { day: Date },
}

impl Flag {
    pub fn name(&self) -> &'static str {
        match self {
            Self::WentUp { .. } => "went_up",
            Self::New { .. } => "new",
            Self::Missed { .. } => "missed",
            Self::StillCharged { .. } => "still_charged",
            Self::TrialEnds { .. } => "trial_ends",
            Self::Renews { .. } => "renews",
        }
    }

    pub fn day(&self) -> Date {
        match self {
            Self::WentUp { day, .. }
            | Self::New { day }
            | Self::Missed { day }
            | Self::StillCharged { day, .. }
            | Self::TrialEnds { day }
            | Self::Renews { day } => *day,
        }
    }
}

/// How long news stays news.
const RECENT_DAYS: i64 = 60;
const TRIAL_NOTICE: i64 = 7;
const RENEWAL_NOTICE: i64 = 30;

impl Item {
    pub fn is_active(&self) -> bool {
        self.state == State::Active
    }

    pub fn is_subscription(&self) -> bool {
        self.kind == Kind::Subscription
    }

    pub fn varies(&self) -> bool {
        !cycles::is_steady(&self.charges, self.every)
    }

    /// What it costs each time: the latest price, or about that if it's different every time.
    pub fn cents(&self) -> i64 {
        self.average(self.charges.len())
            .unwrap_or(self.expected.unwrap_or(0))
    }

    pub fn money(&self, cents: impl Borrow<i64>) -> Money {
        Money::new(*cents.borrow(), self.currency)
    }

    pub fn amount(&self) -> Money {
        self.money(self.cents())
    }

    /// "$17.99", or "~$142.00".
    pub fn price(&self) -> String {
        let about = if self.varies() { "~" } else { "" };
        format!("{about}{}", self.amount())
    }

    pub fn a_year(&self) -> Money {
        self.money(self.cents().saturating_mul(self.every.times_a_year()))
    }

    pub fn a_month(&self) -> Money {
        self.money(rounded(self.a_year().minor, 12))
    }

    fn last(&self) -> Option<&Charge> {
        self.charges.last()
    }

    /// When the bank should have had a charge by now, but doesn't.
    pub fn missed(&self) -> Option<Date> {
        let expected = match self.last() {
            Some(last) => self.every.after(last.day, 1),
            None => self.next_day?,
        };
        let late = days_between(expected, self.known_until?);
        (self.is_active() && late > self.every.grace()).then_some(expected)
    }

    /// The next day it should charge. Nothing if it seems to have stopped.
    pub fn next(&self, today: impl Borrow<Date>) -> Option<Date> {
        let today = *today.borrow();
        if !self.is_active() || self.missed().is_some() {
            return None;
        }
        match (self.last(), self.trial_ends) {
            (None, Some(ends)) if ends >= today => Some(ends),
            (Some(last), _) => Some(self.every.next(last.day, today)),
            (None, ends) => {
                let first = self.next_day.or(ends)?;
                Some(if first >= today {
                    first
                } else {
                    self.every.next(first, today)
                })
            }
        }
    }

    /// Every day it should charge in a stretch of time, both ends included.
    pub fn due(&self, from: Date, to: Date) -> Vec<Date> {
        let Some(first) = self.next(from) else {
            return Vec::new();
        };
        // From the last charge, so that the 31st stays the 31st.
        let start = self.last().map_or(first, |c| c.day);
        (0..)
            .map(|times| self.every.after(start, times))
            .take_while(|day| *day <= to)
            .filter(|day| *day >= first)
            .collect()
    }

    /// What it charged between two days, both included.
    pub fn charges_in(&self, from: Date, to: Date) -> impl Iterator<Item = &Charge> {
        let is_shown = matches!(self.state, State::Active | State::Cancelled);
        let all = self.charges.iter();
        all.filter(move |c| is_shown && (from..=to).contains(&c.day))
    }

    /// The day it should have charged by now, while it can still come.
    pub fn late(&self, today: Date) -> Option<Date> {
        let expected = self.every.after(self.last()?.day, 1);
        (self.is_active() && expected < today && self.missed().is_none()).then_some(expected)
    }

    /// What it was expected to cost between two days, and the next day there that it's due.
    /// A charge counts at the price from before it, so that an increase shows.
    pub fn planned(&self, from: Date, to: Date, today: Date) -> (i64, Option<Date>) {
        let charged = self.charges.iter().enumerate();
        let mut planned = charged
            .filter(|(_, c)| (from..=to).contains(&c.day))
            .fold(0_i64, |sum, (i, _)| sum.saturating_add(self.usual(i)));
        if !self.is_active() || self.missed().is_some() {
            return (planned, None);
        }
        let expected = match (self.last(), self.next_day.or(self.trial_ends)) {
            (Some(last), _) => Some((last.day, 1)),
            (None, first) => first.map(|day| (day, 0)),
        };
        let Some((start, skip)) = expected else {
            return (planned, None);
        };
        let mut due = Vec::new();
        for times in skip.. {
            let day = self.every.after(start, times);
            // One that is a little late can still come this month.
            let is_late = times == 1 && skip == 1 && day < from && (from..=to).contains(&today);
            if day > to {
                break;
            }
            if day >= from || is_late {
                due.push(day.max(from));
            }
        }
        for _ in &due {
            planned = planned.saturating_add(self.cents());
        }
        (planned, due.first().copied())
    }

    /// What one of its charges was expected to be.
    fn usual(&self, index: usize) -> i64 {
        self.average(index).unwrap_or(self.charges[index].cents)
    }

    /// The price after so many charges, or the average of the last few if it varies.
    fn average(&self, count: usize) -> Option<i64> {
        let recent = &self.charges[count.saturating_sub(4)..count];
        let last = recent.last()?;
        if !self.varies() {
            return Some(last.cents);
        }
        let sum: i128 = recent.iter().map(|c| i128::from(c.cents)).sum();
        i64::try_from(sum / recent.len() as i128).ok()
    }

    /// Each price it has had, and since when. Newest first.
    pub fn prices(&self) -> Vec<(Date, Money)> {
        let mut prices: Vec<(Date, Money)> = Vec::new();
        for charge in &self.charges {
            if prices.last().is_none_or(|(_, m)| m.minor != charge.cents) {
                prices.push((charge.day, self.money(charge.cents)));
            }
        }
        prices.reverse();
        prices
    }

    /// What it cost in the year up to a day.
    pub fn paid_since(&self, day: Date) -> Money {
        let paid = self.charges.iter().filter(|c| c.day > day);
        self.money(paid.map(|c| c.cents).fold(0, i64::saturating_add))
    }

    /// The part of the payee's name that finds its charges, for a rule.
    pub fn rule_text(&self) -> Option<&str> {
        match &self.texts[..] {
            [text] if text.chars().count() > 1 => Some(text),
            _ => None,
        }
    }

    /// The name of its icon and color.
    pub fn look(&self) -> &str {
        let category = self.category.as_ref().map(|c| c.look.as_str());
        match (self.service, category) {
            (Some(service), _) => service,
            (None, Some("subscriptions" | "other") | None) => "repeat",
            (None, Some(look)) => look,
        }
    }

    pub fn service_label(&self) -> Option<&'static str> {
        SERVICES
            .iter()
            .find(|s| Some(s.0) == self.service)
            .map(|s| s.1)
    }

    fn has_seen(&self, flag: &str, day: &str) -> bool {
        self.seen.iter().any(|(f, d)| f == flag && d == day)
    }

    /// The latest price increase, if it's still news.
    pub fn increase(&self, today: Date) -> Option<Flag> {
        if self.varies() {
            return None;
        }
        let change = self
            .charges
            .windows(2)
            .rfind(|w| w[0].cents != w[1].cents)?;
        let day = change[1].day;
        let is_news = change[1].cents > change[0].cents && days_between(day, today) <= RECENT_DAYS;
        is_news.then_some(Flag::WentUp {
            from: change[0].cents,
            to: change[1].cents,
            day,
        })
    }

    /// How much the price went up, if it's still news.
    pub fn risen(&self, today: impl Borrow<Date>) -> Option<Money> {
        match self.increase(*today.borrow())? {
            Flag::WentUp { from, to, .. } => Some(self.money(to - from)),
            _ => None,
        }
    }

    /// What people should know, without what they have dealt with.
    pub fn flags(&self, today: Date) -> Vec<Flag> {
        let mut flags = Vec::new();
        if let (State::Cancelled, Some(cancelled), Some(last)) =
            (self.state, self.cancelled_on, self.last())
            && last.day > cancelled
        {
            flags.push(Flag::StillCharged {
                day: last.day,
                cents: last.cents,
            });
        }
        if self.is_active() {
            flags.extend(self.increase(today));
            if let (Some(first), Some(since)) = (self.charges.first(), self.known_since) {
                // It's only new if there is some time before it without charges.
                let before = days_between(since, first.day);
                if before > 35 && days_between(first.day, today) <= RECENT_DAYS {
                    flags.push(Flag::New { day: first.day });
                }
            }
            if let Some(day) = self.missed() {
                flags.push(Flag::Missed { day });
            }
            let soon = |day: Date, notice| (0..=notice).contains(&days_between(today, day));
            if let Some(day) = self.trial_ends.filter(|d| soon(*d, TRIAL_NOTICE)) {
                flags.push(Flag::TrialEnds { day });
            }
            if let Some(day) = self.next(today)
                && self.every == Every::Year
                && Some(day) != self.trial_ends
                && soon(day, RENEWAL_NOTICE)
            {
                flags.push(Flag::Renews { day });
            }
        }
        flags.retain(|f| !self.has_seen(f.name(), &f.day().to_string()));
        flags
    }
}

/// Divides and rounds to the nearest whole number.
fn rounded(number: i64, by: i64) -> i64 {
    (number.saturating_add(by / 2)) / by
}

#[derive(FromRow)]
struct ItemRow {
    id: i64,
    name: String,
    kind: String,
    state: String,
    decided: bool,
    by_hand: bool,
    every: String,
    currency: String,
    amount: Option<i64>,
    next_day: Option<String>,
    account_id: Option<i64>,
    service: Option<String>,
    owner_id: Option<i64>,
    owner: Option<String>,
    category_id: Option<i64>,
    trial_ends: Option<String>,
    cancelled_on: Option<String>,
    cancel_url: Option<String>,
    notes: Option<String>,
}

/// All of them, by name.
pub async fn load(db: &SqlitePool) -> Result<Vec<Item>> {
    let rows: Vec<ItemRow> = sqlx::query_as(
        "SELECT recurring.*, users.name AS owner FROM recurring
         LEFT JOIN users ON users.id = owner_id ORDER BY recurring.name COLLATE NOCASE, recurring.id",
    )
    .fetch_all(db)
    .await?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    type ChargeRow = (i64, i64, String, i64, i64, Option<i64>);
    let charges: Vec<ChargeRow> = sqlx::query_as(
        "SELECT recurring_id, id, day, -amount, account_id, category_id FROM transactions
         WHERE recurring_id IS NOT NULL ORDER BY day, id",
    )
    .fetch_all(db)
    .await?;
    type AccountRow = (i64, String, Option<String>, Option<String>, Option<i64>);
    let accounts: Vec<AccountRow> = sqlx::query_as(
        "SELECT id, name, (SELECT MIN(day) FROM transactions WHERE account_id = accounts.id),
             (SELECT MAX(day) FROM transactions WHERE account_id = accounts.id), complete_at
         FROM accounts",
    )
    .fetch_all(db)
    .await?;
    let texts: Vec<(i64, String)> =
        sqlx::query_as("SELECT recurring_id, text FROM recurring_payees ORDER BY id")
            .fetch_all(db)
            .await?;
    let seen: Vec<(i64, String, String)> =
        sqlx::query_as("SELECT recurring_id, flag, day FROM recurring_seen")
            .fetch_all(db)
            .await?;
    let categories = categories::all(db).await?;

    let mut by_item: HashMap<i64, Vec<(Charge, Option<i64>)>> = HashMap::new();
    for (item, id, day, cents, account_id, category) in charges {
        let charge = Charge {
            id,
            day: day.parse()?,
            cents,
            account_id,
        };
        by_item.entry(item).or_default().push((charge, category));
    }
    let date = |text: Option<String>| text.map(|t| t.parse::<Date>()).transpose();
    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        let mine = by_item.remove(&row.id).unwrap_or_default();
        let last = mine.last();
        let account_id = last.map(|(c, _)| c.account_id).or(row.account_id);
        let account = accounts.iter().find(|a| Some(a.0) == account_id);
        let mut known_until = date(account.and_then(|a| a.3.clone()))?;
        if let Some(moment) = account.and_then(|a| a.4) {
            // A sync without news is news too.
            let moment = Timestamp::from_second(moment)?;
            let day = moment.to_zoned_datetime(TimeZone::system()).date();
            known_until = known_until.max(Some(day));
        }
        let category_id = row.category_id.or(last.and_then(|(_, c)| *c));
        let name = row.service.as_deref();
        let service = match SERVICES.iter().find(|s| Some(s.0) == name) {
            Some(service) => Some(service.0),
            // Someone said that it's none of these.
            None if name.is_some() => None,
            None => guess_service(&row.name),
        };
        items.push(Item {
            id: row.id,
            kind: Kind::from_name(&row.kind).unwrap_or(Kind::Subscription),
            state: State::ALL
                .into_iter()
                .find(|s| s.name() == row.state)
                .unwrap_or(State::Active),
            decided: row.decided,
            by_hand: row.by_hand,
            every: Every::from_name(&row.every).unwrap_or(Every::Month),
            currency: row.currency.parse()?,
            service,
            account: account.map(|a| (a.0, a.1.clone())),
            owner: row.owner_id.zip(row.owner),
            category: categories
                .iter()
                .find(|c| Some(c.id) == category_id)
                .cloned(),
            trial_ends: date(row.trial_ends)?,
            cancelled_on: date(row.cancelled_on)?,
            cancel_url: row.cancel_url,
            notes: row.notes,
            expected: row.amount,
            next_day: date(row.next_day)?,
            known_since: date(account.and_then(|a| a.2.clone()))?,
            known_until,
            texts: texts
                .iter()
                .filter(|t| t.0 == row.id)
                .map(|t| t.1.clone())
                .collect(),
            seen: seen
                .iter()
                .filter(|s| s.0 == row.id)
                .map(|s| (s.1.clone(), s.2.clone()))
                .collect(),
            charges: mine.into_iter().map(|(c, _)| c).collect(),
            name: row.name,
        });
    }
    Ok(items)
}

/// Two or more that may do the same thing.
pub struct Overlap<'a> {
    pub items: Vec<&'a Item>,
    /// Such as "music", or nothing if it's the same service twice.
    pub service: Option<&'static str>,
}

impl Overlap<'_> {
    /// For a form.
    pub fn ids(&self) -> String {
        let ids: Vec<String> = self.items.iter().map(|i| i.id.to_string()).collect();
        ids.join(",")
    }
}

/// Finds services that are paid for twice, or that do the same as another one.
pub fn overlaps(items: &[Item]) -> Vec<Overlap<'_>> {
    let active = || {
        let mut all = items.iter();
        std::iter::from_fn(move || all.find(|i| i.is_active() && i.is_subscription()))
    };
    let mut found: Vec<Overlap> = Vec::new();
    for item in active() {
        let twins: Vec<&Item> = active()
            .filter(|o| {
                o.id == item.id
                    || (o.every == item.every
                        && o.name.to_lowercase() == item.name.to_lowercase()
                        && o.account.as_ref().map(|a| a.0) != item.account.as_ref().map(|a| a.0))
            })
            .collect();
        if twins.len() > 1 && twins[0].id == item.id {
            found.push(Overlap {
                items: twins,
                service: None,
            });
        }
    }
    for (service, _, _) in SERVICES {
        let mut names = HashSet::new();
        let same: Vec<&Item> = active()
            .filter(|i| i.service == Some(service) && names.insert(i.name.to_lowercase()))
            .collect();
        if same.len() > 1 {
            found.push(Overlap {
                items: same,
                service: Some(service),
            });
        }
    }
    // A new one brings it up again.
    found.retain(|o| o.items.iter().any(|i| !i.has_seen("overlap", "")));
    found
}

/// How many things need a look.
pub fn attention(items: &[Item], today: Date) -> usize {
    items.iter().map(|i| i.flags(today).len()).sum::<usize>() + overlaps(items).len()
}

/// What some of them cost together.
pub struct Cost {
    pub count: usize,
    pub a_month: Money,
    pub a_year: Money,
    /// How many have another currency, which can't be added.
    pub left_out: usize,
}

/// Adds up the active ones of a kind.
pub fn cost(items: &[Item], kind: Kind) -> Option<Cost> {
    let active = || items.iter().filter(|i| i.is_active() && i.kind == kind);
    let currency = active().next()?.currency;
    let mut cost = Cost {
        count: 0,
        a_month: Money::new(0, currency),
        a_year: Money::new(0, currency),
        left_out: 0,
    };
    for item in active() {
        if item.currency == currency {
            cost.count += 1;
            cost.a_year.minor = cost.a_year.minor.saturating_add(item.a_year().minor);
        } else {
            cost.left_out += 1;
        }
    }
    cost.a_month.minor = rounded(cost.a_year.minor, 12);
    Some(cost)
}

/// Keeps it, or says that it isn't one.
pub async fn track(db: &SqlitePool, id: i64, tracked: bool) -> sqlx::Result<()> {
    let state = if tracked {
        State::Active
    } else {
        State::Dismissed
    };
    sqlx::query("UPDATE recurring SET state = ?, decided = 1, cancelled_on = NULL WHERE id = ?")
        .bind(state.name())
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn cancel(db: &SqlitePool, id: i64, today: Date) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE recurring SET state = 'cancelled', decided = 1, cancelled_on = ? WHERE id = ?",
    )
    .bind(today.to_string())
    .bind(id)
    .execute(db)
    .await?;
    Ok(())
}

/// Agrees with everything that was found, apart from what it wasn't sure about.
pub async fn confirm(db: &SqlitePool) -> sqlx::Result<()> {
    sqlx::query("UPDATE recurring SET decided = 1 WHERE state = 'active'")
        .execute(db)
        .await?;
    Ok(())
}

/// Hides something that people have dealt with.
pub async fn mark_seen(db: &SqlitePool, id: i64, flag: &str, day: &str) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO recurring_seen (recurring_id, flag, day)
         SELECT id, ?, ? FROM recurring WHERE id = ? ON CONFLICT DO NOTHING",
    )
    .bind(flag)
    .bind(day)
    .bind(id)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn delete(db: &SqlitePool, id: i64) -> sqlx::Result<()> {
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query("DELETE FROM recurring WHERE id = ? AND by_hand = 1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    refresh(&mut tx).await?;
    tx.commit().await
}

/// Puts one into another, with its charges. Returns false if they can't be the same.
pub async fn merge(db: &SqlitePool, from: i64, into: i64) -> sqlx::Result<bool> {
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    let merged = sqlx::query(
        "UPDATE recurring SET decided = 1,
             amount = COALESCE(recurring.amount, f.amount),
             next_day = COALESCE(recurring.next_day, f.next_day),
             service = COALESCE(recurring.service, f.service),
             owner_id = COALESCE(recurring.owner_id, f.owner_id),
             category_id = COALESCE(recurring.category_id, f.category_id),
             trial_ends = COALESCE(recurring.trial_ends, f.trial_ends),
             cancel_url = COALESCE(recurring.cancel_url, f.cancel_url),
             notes = COALESCE(recurring.notes, f.notes)
         FROM recurring f
         WHERE f.id = ? AND recurring.id = ? AND f.id <> recurring.id
             AND f.currency = recurring.currency",
    )
    .bind(from)
    .bind(into)
    .execute(&mut *tx)
    .await?;
    if merged.rows_affected() == 0 {
        return Ok(false);
    }
    sqlx::query("UPDATE recurring_payees SET recurring_id = ? WHERE recurring_id = ?")
        .bind(into)
        .bind(from)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM recurring WHERE id = ?")
        .bind(from)
        .execute(&mut *tx)
        .await?;
    refresh(&mut tx).await?;
    tx.commit().await?;
    Ok(true)
}

/// What a person can fill in.
pub struct Details {
    pub name: String,
    pub kind: Kind,
    pub every: Every,
    /// Only matter until there are charges.
    pub amount: Option<Money>,
    pub next_day: Option<Date>,
    pub account_id: Option<i64>,
    /// A service's name, or "other".
    pub service: Option<String>,
    pub owner_id: Option<i64>,
    pub category_id: Option<i64>,
    pub trial_ends: Option<Date>,
    pub cancel_url: Option<String>,
    pub notes: Option<String>,
}

/// Changes one, or adds one by hand. A new one also gets the charges with `payee` in their name.
pub async fn save(
    db: &SqlitePool,
    id: Option<i64>,
    details: &Details,
    payee: &str,
) -> sqlx::Result<i64> {
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    let id = match id {
        Some(id) => id,
        None => {
            let currency = details.amount.map_or(Currency::USD, |a| a.currency);
            let id = sqlx::query_scalar(
                "INSERT INTO recurring (name, kind, state, by_hand, every, currency, created_at)
                 VALUES ('new', 'subscription', 'active', 1, 'month', ?, ?) RETURNING id",
            )
            .bind(currency.code().to_owned())
            .bind(now())
            .fetch_one(&mut *tx)
            .await?;
            add_payee(&mut tx, id, &payee.to_lowercase(), true, (None, None)).await?;
            id
        }
    };
    let text = |day: Option<Date>| day.map(|d| d.to_string());
    sqlx::query(
        "UPDATE recurring SET name = ?, kind = ?, every = ?, amount = COALESCE(?, amount),
             next_day = COALESCE(?, next_day), account_id = COALESCE(?, account_id), service = ?,
             owner_id = (SELECT id FROM users WHERE id = ?), category_id = ?, trial_ends = ?,
             cancel_url = ?, notes = ?, decided = 1
         WHERE id = ?",
    )
    .bind(&details.name)
    .bind(details.kind.name())
    .bind(details.every.name())
    .bind(details.amount.map(|a| a.minor))
    .bind(text(details.next_day))
    .bind(details.account_id)
    .bind(&details.service)
    .bind(details.owner_id)
    .bind(details.category_id)
    .bind(text(details.trial_ends))
    .bind(&details.cancel_url)
    .bind(&details.notes)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    refresh(&mut tx).await?;
    tx.commit().await?;
    Ok(id)
}

/// How far back the transactions go, from accounts that are tracked.
pub async fn oldest(db: &SqlitePool) -> Result<Option<Date>> {
    let day: Option<String> = sqlx::query_scalar(
        "SELECT MIN(day) FROM transactions JOIN accounts ON accounts.id = account_id
         WHERE tracked = 1 AND gone_at IS NULL",
    )
    .fetch_one(db)
    .await?;
    Ok(day.map(|d| d.parse()).transpose()?)
}

/// The five weeks to show, starting on a Sunday. On a Saturday, that is tomorrow.
pub fn five_weeks(today: Date) -> Vec<Date> {
    let tomorrow = today.saturating_add(1.days());
    let back = i64::from(tomorrow.weekday().to_sunday_zero_offset());
    let start = tomorrow.saturating_sub(back.days());
    (0..35).map(|n| start.saturating_add(n.days())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guesses_what_things_are() {
        assert_eq!(guess_service("Ironworks Gym"), Some("fitness"));
        assert_eq!(guess_service("NETFLIX.COM"), Some("video"));
        assert_eq!(guess_service("Good Gymnastics"), Some("fitness"));
        assert_eq!(guess_service("Sinews Therapy"), None);
        let kind = |name, look| guess_kind(name, look, false, 5_000);
        assert_eq!(kind("City Electric", None), Kind::Bill);
        assert_eq!(
            kind("Pencil Rental Club", Some("subscriptions")),
            Kind::Subscription
        );
        assert_eq!(kind("Anything", Some("insurance")), Kind::Bill);
        assert_eq!(kind("Anything", None), Kind::Subscription);
        assert_eq!(guess_kind("Oak Property", None, false, 150_000), Kind::Bill);
    }

    #[test]
    fn makes_names_readable() {
        assert_eq!(readable("STREAMBOX.COM VIDEO"), "Streambox.com Video");
        assert_eq!(readable("PlayPort"), "PlayPort");
    }

    #[test]
    fn five_weeks_start_with_what_is_next() {
        use jiff::civil::date;
        // A Saturday, as in the designs.
        let weeks = five_weeks(date(2026, 12, 26));
        assert_eq!(
            (weeks[0], weeks[34]),
            (date(2026, 12, 27), date(2027, 1, 30))
        );
        assert_eq!(five_weeks(date(2026, 12, 30))[0], date(2026, 12, 27));
    }
}
