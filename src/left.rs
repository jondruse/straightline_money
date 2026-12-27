//! What is left to spend: the money in checking, minus what will leave it before the next
//! payday or the end of the month.

use anyhow::Result;
use jiff::{ToSpan, civil::Date};
use sqlx::SqlitePool;

use crate::{
    accounts::{self, Kind, Listed},
    cycles::days_between,
    forecast::{self, Account, Move, Reason},
    goals::{self, Goal},
    money::{Currency, Money},
    recurring::Item,
};

/// How far to look.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Until {
    #[default]
    Payday,
    Month,
}

impl Until {
    pub fn name(self) -> &'static str {
        match self {
            Self::Payday => "payday",
            Self::Month => "month",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        [Self::Payday, Self::Month]
            .into_iter()
            .find(|u| u.name() == name)
    }
}

/// A payday that is further away than this isn't looked for.
const FARTHEST_PAYDAY: i64 = 45;
/// The list goes on for at least this many days, even if payday is tomorrow.
const LISTED_DAYS: i64 = 7;
/// What goals need is known for a month, and counted by the day.
const MONTH_DAYS: i64 = 30;

/// One part of the sum. Money out is negative.
pub struct Line {
    pub words: String,
    pub minor: i64,
    /// Whether it's an estimate.
    pub about: bool,
}

pub struct Sum {
    /// The accounts it starts from.
    pub accounts: Vec<String>,
    pub held: i64,
    pub lines: Vec<Line>,
    pub left: i64,
    /// If it's lower on some day before the end, because a bill comes before the pay.
    pub lowest: Option<(Date, i64)>,
    /// The oldest news in it, if that's not today's.
    pub old: Option<Date>,
    /// Pay that should have come by now. It isn't counted until it does.
    pub late_pay: Option<Move>,
}

/// Something that is due soon.
pub struct Coming {
    /// Its ID, if it's a subscription or a bill.
    pub item: Option<i64>,
    pub name: String,
    pub look: String,
    pub day: Date,
    /// Money out is negative.
    pub amount: Money,
    pub about: bool,
    /// Why it isn't part of the sum, if it isn't.
    pub aside: Option<String>,
    /// Whether a credit card pays for it.
    pub on_card: bool,
}

pub struct Left {
    pub currency: Currency,
    /// What it looks ahead to. That's the end of the month if no payday was found.
    pub until: Until,
    pub payday: Option<Date>,
    /// The last day that counts.
    pub end: Date,
    pub days: i64,
    /// Nothing if no checking account has a balance.
    pub sum: Option<Sum>,
    /// In order, a little past the end if that's near.
    pub coming: Vec<Coming>,
    /// Checking accounts without a balance.
    pub unknown: Vec<(i64, String)>,
    /// Checking accounts that hold the money for a goal.
    pub kept: Vec<String>,
    /// Credit cards without a balance.
    pub unknown_cards: Vec<(i64, String)>,
    /// What the credit cards are owed.
    pub owed: i64,
    /// Whether a card payment is part of the sum.
    pub pays_card: bool,
    /// The first card payment that comes later, if none is.
    pub later_card: Option<Move>,
}

impl Left {
    pub fn money(&self, minor: impl std::borrow::Borrow<i64>) -> Money {
        Money::new(*minor.borrow(), self.currency)
    }

    /// Whether a card pays for something in the list.
    pub fn has_card_bills(&self) -> bool {
        self.coming.iter().any(|c| c.on_card)
    }

    /// What that comes to each day.
    pub fn a_day(&self) -> Option<Money> {
        let left = self.sum.as_ref()?.safe();
        (left > 0).then(|| self.money(left / self.days))
    }
}

impl Sum {
    /// What can be spent now without running out on the way.
    pub fn safe(&self) -> i64 {
        self.lowest.map_or(self.left, |(_, minor)| minor)
    }
}

pub async fn load(
    db: &SqlitePool,
    items: &[Item],
    today: Date,
    asked: Until,
) -> Result<Option<Left>> {
    let currency = accounts::main_currency(db).await?;
    let month_end = today.last_of_month();
    let far = today.saturating_add(FARTHEST_PAYDAY.days());
    let all = forecast::load(db, items, today, far.max(month_end)).await?;
    let goals = goals::load(db, today).await?;
    let mut listed = accounts::list(db).await?;
    listed.retain(|a| a.currency == currency);
    let is_kept = |id: i64| {
        let mut on = goals.iter().filter_map(|g| g.account.as_ref());
        on.any(|(account, _)| *account == id)
    };
    let checking = || listed.iter().filter(|a| a.kind == Kind::Checking);
    let unknown = checking().filter(|a| a.balance.is_none() && !is_kept(a.id));
    let unknown: Vec<(i64, String)> = unknown.map(|a| (a.id, a.name.clone())).collect();
    let kept = checking().filter(|a| is_kept(a.id)).map(|a| a.name.clone());
    let kept = kept.collect();
    let is_counted =
        |a: &&Account| a.kind == Kind::Checking && a.currency == currency && !is_kept(a.id);
    let counted: Vec<&Account> = all.iter().filter(is_counted).collect();

    let payday = payday(&counted, today);
    let (until, end) = match (asked, payday) {
        (Until::Payday, Some(day)) => (asked, day.saturating_sub(1.day())),
        _ => (Until::Month, month_end),
    };
    let days = days_between(today, end) + 1;
    let cards = listed.iter().filter(|a| a.kind == Kind::CreditCard);
    let cards: Vec<i64> = cards.map(|a| a.id).collect();
    let coming = coming(items, &counted, &cards, today, until, end);
    let sum = (!counted.is_empty()).then(|| {
        let shares = shares(&goals, &all, currency, today, days);
        add_up(&counted, shares, today, end)
    });
    if sum.is_none() && unknown.is_empty() && coming.is_empty() {
        return Ok(None);
    }
    let owes = |a: &&Listed| a.kind == Kind::CreditCard;
    let owed = listed.iter().filter(owes).filter_map(|a| a.balance);
    let card = |m: &&&Move| m.reason == Reason::CardPayment;
    let moves = || counted.iter().flat_map(|a| &a.moves).collect::<Vec<_>>();
    let pays_card = moves().iter().filter(card).any(|m| m.day <= end);
    let later = moves().into_iter().filter(|m| card(&m) && m.day > end);
    let later_card = later.min_by_key(|m| m.day).cloned();
    Ok(Some(Left {
        currency,
        until,
        payday,
        end,
        days,
        sum,
        coming,
        unknown,
        kept,
        unknown_cards: listed
            .iter()
            .filter(owes)
            .filter(|a| a.balance.is_none())
            .map(|a| (a.id, a.name.clone()))
            .collect(),
        owed: owed.fold(0, |sum: i64, b| sum.saturating_sub(b.minor.min(0))),
        pays_card,
        later_card: later_card.filter(|_| !pays_card),
    }))
}

/// The next day that regular pay comes in. Interest and other small change isn't pay.
fn payday(counted: &[&Account], today: Date) -> Option<Date> {
    let income = counted.iter().flat_map(|a| &a.moves);
    let income = income.filter(|m| m.reason == Reason::Income && m.day > today);
    let income: Vec<&Move> = income.collect();
    let most = income.iter().map(|m| m.minor).max()?;
    let pay = income.iter().filter(|m| m.minor >= most / 4);
    let last = today.saturating_add(FARTHEST_PAYDAY.days());
    pay.map(|m| m.day).min().filter(|day| *day <= last)
}

/// Whether income can be counted on. What should have come by today may still be missing, but
/// what fell between old news and now has probably arrived.
fn has_come(account: &Account, day: Date, today: Date) -> bool {
    day > today || (account.known < day && day < today)
}

fn add_up(counted: &[&Account], shares: Vec<Line>, today: Date, end: Date) -> Sum {
    let held = counted
        .iter()
        .fold(0_i64, |sum, a| sum.saturating_add(a.opening));
    let mut parts = [(0_i64, false); 4];
    let mut moved: Vec<(Date, i64)> = Vec::new();
    let mut late_pay = None;
    for account in counted {
        for m in account.moves.iter().filter(|m| m.day <= end) {
            let part = match m.reason {
                Reason::Bill(_) => 0,
                Reason::CardPayment => 1,
                Reason::Transfer => 2,
                Reason::Income => 3,
            };
            if m.reason == Reason::Income && !has_come(account, m.day, today) {
                late_pay = Some(m.clone());
                continue;
            }
            parts[part].0 = parts[part].0.saturating_add(m.minor);
            // Transfers and pay are counted at their usual amounts.
            parts[part].1 |= m.about;
            moved.push((m.day.max(today), m.minor));
        }
    }
    let [bills, cards, transfers, income] = parts;
    let old = counted.iter().map(|a| a.known).filter(|day| *day < today);
    let since = counted.iter().fold(0_i64, |sum, a| {
        let a_day = a.a_day().map_or(0, |m| m.minor);
        sum.saturating_sub(a_day.saturating_mul(days_between(a.known, today)))
    });
    let line = |words: &str, (minor, about): (i64, bool)| Line {
        words: words.into(),
        minor,
        about,
    };
    let mut lines = vec![
        line("Everyday spending since then", (since, true)),
        line("Bills and subscriptions", bills),
        line("Card payments", cards),
    ];
    lines.push(if transfers.0 > 0 {
        line("Transfers from savings", transfers)
    } else {
        line("Transfers to savings", transfers)
    });
    lines.extend(shares);
    lines.push(line("Money coming in", income));
    lines.retain(|l| l.minor != 0);

    let left = lines
        .iter()
        .fold(held, |sum, l| sum.saturating_add(l.minor));
    // The same sum day by day. What has no day of its own is taken out first.
    let dated = moved
        .iter()
        .fold(0_i64, |sum, (_, minor)| sum.saturating_add(*minor));
    let mut now = left.saturating_sub(dated);
    moved.sort_by_key(|(day, minor)| (*day, *minor));
    let mut lowest: Option<(Date, i64)> = None;
    for (day, minor) in moved {
        now = now.saturating_add(minor);
        if now < lowest.map_or(left, |(_, least)| least) {
            lowest = Some((day, now));
        }
    }
    Sum {
        accounts: counted.iter().map(|a| a.name.clone()).collect(),
        held,
        lines,
        left,
        lowest,
        old: old.min(),
        late_pay,
    }
}

/// What to put aside for goals that have a date. A goal whose account already gets a regular
/// transfer is left out, because the transfer is counted.
fn shares(
    goals: &[Goal],
    all: &[Account],
    currency: Currency,
    today: Date,
    days: i64,
) -> Vec<Line> {
    let gets_transfers = |goal: &Goal| {
        let account = goal.account.as_ref();
        let account = account.and_then(|(id, _)| all.iter().find(|a| a.id == *id));
        account.is_some_and(|a| {
            let mut moves = a.moves.iter();
            moves.any(|m| m.reason == Reason::Transfer && m.minor > 0)
        })
    };
    let open = goals.iter().filter(|g| g.currency == currency);
    let open = open.filter(|g| !gets_transfers(g));
    open.filter_map(|goal| {
        let a_month = i128::from(goal.needed(today)?);
        let share = a_month * i128::from(days) / i128::from(MONTH_DAYS);
        let share = i64::try_from(share).unwrap_or(i64::MAX);
        Some(Line {
            words: format!("For {}", goal.name),
            minor: -share.min(goal.remaining()),
            about: true,
        })
    })
    .collect()
}

fn coming(
    items: &[Item],
    counted: &[&Account],
    cards: &[i64],
    today: Date,
    until: Until,
    end: Date,
) -> Vec<Coming> {
    let last = end.max(today.saturating_add(LISTED_DAYS.days()));
    let later = |day: Date| {
        let words = match until {
            Until::Payday if days_between(end, day) == 1 => "on payday",
            Until::Payday => "after payday",
            Until::Month => "next month",
        };
        (day > end).then(|| words.to_owned())
    };
    let mut found = Vec::new();
    for account in counted {
        for m in account.moves.iter().filter(|m| m.day <= last) {
            let is_late = m.reason == Reason::Income && !has_come(account, m.day, today);
            let item = match m.reason {
                Reason::Bill(id) => Some(id),
                _ => None,
            };
            found.push(Coming {
                item,
                name: m.name.clone(),
                look: m.look.clone(),
                day: m.day,
                amount: account.money(m.minor),
                about: m.about,
                aside: later(m.day).or(is_late.then(|| "not counted yet".into())),
                on_card: false,
            });
        }
    }
    // The rest are paid by a card, or by an account that isn't part of the sum.
    let is_in = |id: i64| {
        let mut moves = counted.iter().flat_map(|a| &a.moves);
        moves.any(|m| m.reason == Reason::Bill(id))
    };
    for item in items.iter().filter(|i| !is_in(i.id)) {
        let days = item.late(today).into_iter().chain(item.due(today, last));
        found.extend(days.map(|day| {
            Coming {
                item: Some(item.id),
                name: item.name.clone(),
                look: item.look().to_owned(),
                day,
                amount: item.money(-item.cents()),
                about: item.varies(),
                aside: Some(match &item.account {
                    Some((_, name)) => format!("on {name}"),
                    None => "not counted".into(),
                }),
                on_card: item
                    .account
                    .as_ref()
                    .is_some_and(|(id, _)| cards.contains(id)),
            }
        }));
    }
    found.sort_by(|a, b| (a.day, &a.name).cmp(&(b.day, &b.name)));
    found
}
