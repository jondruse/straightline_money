//! What each account will probably hold in the coming weeks.
//!
//! It starts from the latest balance, then counts bills, regular income and transfers on the
//! days they are due, and an average for everything else.

use std::collections::BTreeMap;

use anyhow::Result;
use jiff::{ToSpan, civil::Date};
use sqlx::{FromRow, QueryBuilder, Sqlite, SqlitePool};

use crate::{
    accounts::{self, Kind},
    categories,
    cycles::{self, Charge, Every, days_between},
    money::{Currency, Money},
    recurring::{Item, State},
    transactions::FLOW,
    worth,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// A subscription or a bill, with its ID.
    Bill(i64),
    Income,
    Transfer,
    /// A payment to a credit card that is in Straightline too.
    CardPayment,
}

/// Money that is expected to come in or go out, or that already did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Move {
    pub day: Date,
    /// Money out is negative.
    pub minor: i64,
    pub name: String,
    pub look: String,
    pub reason: Reason,
    /// Whether the amount is different every time.
    pub about: bool,
    /// The account on the other side of a transfer, if Straightline knows it.
    pub other: Option<i64>,
}

pub struct Account {
    pub id: i64,
    pub name: String,
    pub kind: Kind,
    pub currency: Currency,
    /// The last day that the account has news from. If that's a few days ago, it's today.
    pub known: Date,
    /// What it held then. Zero if nobody knows.
    pub opening: i64,
    pub has_balance: bool,
    /// What is expected after that, by day.
    pub moves: Vec<Move>,
    /// The same regular things that already happened, but not bills.
    pub past: Vec<Move>,
    /// Transfers that happened without a rhythm, to or from an account that isn't a card.
    pub once: Vec<Move>,
    /// Spending that isn't regular, and the number of days it was spread over.
    everyday: (i64, i64),
}

/// News that is this many days old still counts as today's.
const FRESH_DAYS: i64 = 3;
/// How far back everyday spending is averaged, and the least that says anything.
const EVERYDAY_DAYS: i64 = 90;
const EVERYDAY_LEAST: i64 = 14;

impl Account {
    pub fn money(&self, minor: impl std::borrow::Borrow<i64>) -> Money {
        Money::new(*minor.borrow(), self.currency)
    }

    /// What it should hold at the end of each day, both ends included.
    pub fn days(&self, from: Date, to: Date) -> Vec<(Date, i64)> {
        let (spent, window) = self.everyday;
        let mut moves = self.moves.iter().peekable();
        let mut moved = 0_i64;
        let mut days = Vec::new();
        for n in 0..=days_between(self.known, to).max(0) {
            let day = self.known.saturating_add(n.days());
            // The balance already has that day's own changes, so what is late or still due
            // then comes a day later.
            while let Some(next) = moves.next_if(|m| n > 0 && m.day <= day) {
                moved = moved.saturating_add(next.minor);
            }
            if day >= from {
                let everyday = i128::from(spent) * i128::from(n) / i128::from(window.max(1));
                let everyday = i64::try_from(everyday).unwrap_or(i64::MAX);
                let minor = self.opening.saturating_add(moved).saturating_sub(everyday);
                days.push((day, minor));
            }
        }
        days
    }

    /// The first of the days when it should hold the least.
    pub fn lowest(&self, from: Date, to: Date) -> Option<(Date, i64)> {
        let days = self.days(from, to);
        days.into_iter().min_by_key(|(_, minor)| *minor)
    }

    /// Everyday spending, on average.
    pub fn a_day(&self) -> Option<Money> {
        let (spent, window) = self.everyday;
        (spent > 0).then(|| self.money(spent / window.max(1)))
    }
}

#[derive(FromRow)]
struct Row {
    id: i64,
    account_id: i64,
    day: String,
    amount: i64,
    description: String,
    recurring_id: Option<i64>,
    is_transfer: bool,
    flow: Option<String>,
    to_card: bool,
    other: Option<i64>,
}

/// The checking and savings accounts that have a balance, checking and the busiest first.
pub async fn load(
    db: &SqlitePool,
    items: &[Item],
    today: Date,
    until: Date,
) -> Result<Vec<Account>> {
    let mut all = load_all(db, items, today, until).await?;
    all.retain(|a| a.has_balance);
    Ok(all)
}

/// The same, with the accounts that have no balance but do have transactions.
pub async fn load_all(
    db: &SqlitePool,
    items: &[Item],
    today: Date,
    until: Date,
) -> Result<Vec<Account>> {
    let held = worth::load(db).await?;
    let mut query = QueryBuilder::<Sqlite>::new(
        "SELECT t.id, t.account_id, t.day, t.amount, t.description, t.recurring_id,
             t.is_transfer, o.kind IS 'credit_card' AS to_card, o.id AS other, ",
    );
    query.push(FLOW).push(
        " AS flow FROM transactions t JOIN accounts a ON a.id = t.account_id
         LEFT JOIN categories c ON c.id = t.category_id
         LEFT JOIN transactions other ON other.id = t.transfer_with
         LEFT JOIN accounts o ON o.id = other.account_id
         WHERE a.tracked = 1 AND t.gone_at IS NULL AND a.kind IN ('checking', 'savings')
         ORDER BY t.day, t.id",
    );
    let rows: Vec<Row> = query.build_query_as().fetch_all(db).await?;
    let mut by_account: BTreeMap<i64, Vec<(Date, Row)>> = BTreeMap::new();
    for row in rows {
        let day = row.day.parse()?;
        by_account
            .entry(row.account_id)
            .or_default()
            .push((day, row));
    }

    let mut listed = accounts::list(db).await?;
    listed.retain(|a| matches!(a.kind, Kind::Checking | Kind::Savings));
    listed.sort_by_key(|a| (a.kind != Kind::Checking, -a.transactions, a.id));
    let mut found = Vec::new();
    for (place, account) in listed.into_iter().enumerate() {
        let rows = by_account.remove(&account.id).unwrap_or_default();
        let held = held.iter().find(|a| a.id == account.id);
        let since = held.and_then(worth::Account::balance_day);
        // A bank's own balance is only as new as the bank says.
        let moved = rows.last().map(|(day, _)| *day);
        let newest = match (since, moved) {
            (Some(since), _) if account.connected => since,
            (since, moved) => match since.max(moved) {
                Some(day) => day,
                None => continue,
            },
        };
        let known = if days_between(newest, today) <= FRESH_DAYS {
            today
        } else {
            newest
        };
        let mut moves = Vec::new();
        for item in items.iter().filter(|i| i.currency == account.currency) {
            // One that was added by hand may not say which account pays.
            let is_mine = match &item.account {
                Some((id, _)) => *id == account.id,
                None => place == 0,
            };
            if is_mine {
                let late = item.late(known).into_iter();
                moves.extend(late.chain(item.due(known, until)).map(|day| Move {
                    day,
                    minor: -item.cents(),
                    name: item.name.clone(),
                    look: item.look().to_owned(),
                    reason: Reason::Bill(item.id),
                    about: item.varies(),
                    other: None,
                }));
            }
        }
        let regular = regular(&rows, known, until);
        moves.extend(regular.moves);
        moves.sort_by_key(|m| m.day);

        // What is left is everyday spending. Card payments without a rhythm are part of it.
        let start = rows.first().map_or(known, |(day, _)| *day);
        let start = start.max(known.saturating_sub((EVERYDAY_DAYS - 1).days()));
        let window = days_between(start, known) + 1;
        let is_known = |id: Option<i64>| {
            let item = items.iter().find(|i| Some(i.id) == id);
            item.is_some_and(|i| matches!(i.state, State::Active | State::Cancelled))
        };
        let everyday = rows
            .iter()
            .filter(|(day, row)| {
                *day >= start
                    && (row.flow.as_deref() == Some("out") || (row.to_card && row.amount < 0))
                    && !is_known(row.recurring_id)
                    && !regular.ids.contains(&row.id)
            })
            .fold(0_i64, |sum, (_, row)| sum.saturating_sub(row.amount));
        let once = rows.iter().filter(|(_, row)| {
            let is_known = regular.ids.contains(&row.id);
            row.is_transfer && row.other.is_some() && !row.to_card && !is_known
        });
        let once = once.map(|(day, row)| Move {
            day: *day,
            minor: row.amount,
            name: categories::payee_stem(&row.description),
            look: "transfer".into(),
            reason: Reason::Transfer,
            about: false,
            other: row.other,
        });
        found.push(Account {
            id: account.id,
            name: account.name,
            kind: account.kind,
            currency: account.currency,
            known,
            opening: account.balance.map_or(0, |b| b.minor),
            has_balance: account.balance.is_some(),
            moves,
            once: once.collect(),
            past: regular.past,
            everyday: if window >= EVERYDAY_LEAST {
                (everyday.max(0), window)
            } else {
                (0, 1)
            },
        });
    }
    Ok(found)
}

#[derive(Default)]
struct Regular {
    moves: Vec<Move>,
    past: Vec<Move>,
    /// The transactions that belong to it.
    ids: Vec<i64>,
}

/// Finds income and transfers that keep coming, by payee.
fn regular(rows: &[(Date, Row)], known: Date, until: Date) -> Regular {
    let mut groups: BTreeMap<(String, bool), Vec<(Date, &Row)>> = BTreeMap::new();
    for (day, row) in rows {
        let comes_in = row.amount > 0;
        let is_income = comes_in && row.flow.as_deref() == Some("in");
        if (is_income || row.is_transfer) && row.amount != 0 {
            let payee = categories::payee_stem(&row.description).to_lowercase();
            groups
                .entry((payee, comes_in))
                .or_default()
                .push((*day, row));
        }
    }
    let mut found = Regular::default();
    for ((_, comes_in), group) in groups {
        let charges: Vec<Charge> = group
            .iter()
            .map(|(day, row)| Charge {
                id: row.id,
                day: *day,
                cents: row.amount.saturating_abs(),
                account_id: row.account_id,
            })
            .collect();
        for (every, chain) in rhythms(&charges) {
            let last = &chain[chain.len() - 1];
            let make = |day, cents: i64, about| {
                let row = group.iter().find(|(_, r)| r.id == last.id);
                let name = row.map(|(_, r)| categories::payee_stem(&r.description));
                let is_transfer = row.is_some_and(|(_, r)| r.is_transfer);
                let pays_card = !comes_in && row.is_some_and(|(_, r)| r.to_card);
                Move {
                    day,
                    minor: if comes_in { cents } else { -cents },
                    name: name.unwrap_or_default(),
                    look: if is_transfer { "transfer" } else { "income" }.into(),
                    reason: if pays_card {
                        Reason::CardPayment
                    } else if is_transfer {
                        Reason::Transfer
                    } else {
                        Reason::Income
                    },
                    about,
                    other: row.and_then(|(_, r)| r.other),
                }
            };
            found.ids.extend(chain.iter().map(|c| c.id));
            found
                .past
                .extend(chain.iter().map(|c| make(c.day, c.cents, false)));
            if days_between(every.after(last.day, 1), known) > every.grace() {
                continue;
            }
            let varies = !cycles::is_steady(&chain, every);
            let recent = &chain[chain.len().saturating_sub(if varies { 4 } else { 1 })..];
            let sum: i128 = recent.iter().map(|c| i128::from(c.cents)).sum();
            let cents = i64::try_from(sum / recent.len() as i128).unwrap_or(0);
            found.moves.extend(
                (1..)
                    .map(|times| every.after(last.day, times))
                    .take_while(|day| *day <= until)
                    .map(|day| make(day, cents, varies)),
            );
        }
    }
    found
}

/// The rhythm of some payments. Two of them if someone is paid twice a month.
fn rhythms(charges: &[Charge]) -> Vec<(Every, Vec<Charge>)> {
    if let Some(rhythm) = cycles::detect(charges) {
        return vec![(rhythm.every, charges.to_vec())];
    }
    let half =
        |from: usize| -> Vec<Charge> { charges.iter().skip(from).step_by(2).cloned().collect() };
    let halves = [half(0), half(1)];
    let is_monthly = |half: &Vec<Charge>| {
        cycles::detect(half).is_some_and(|r| r.every == Every::Month && r.sure)
    };
    if halves.iter().all(is_monthly) {
        return halves.into_iter().map(|h| (Every::Month, h)).collect();
    }
    // Something else from the same payee, such as a bonus, can hide the rhythm.
    for every in [Every::TwoWeeks, Every::Month, Every::Week] {
        let chain = cycles::chain(charges, every);
        let chain: Vec<Charge> = chain.into_iter().map(|i| charges[i].clone()).collect();
        let is_most = chain.len() >= 3 && chain.len() * 3 >= charges.len() * 2;
        if is_most && cycles::detect(&chain).is_some_and(|r| r.every == every) {
            return vec![(every, chain)];
        }
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    fn paid(all: &[(Date, i64)]) -> Vec<Charge> {
        let make = |(id, (day, cents)): (usize, &(Date, i64))| Charge {
            id: id as i64,
            day: *day,
            cents: *cents,
            account_id: 1,
        };
        all.iter().enumerate().map(make).collect()
    }

    #[test]
    fn finds_pay_twice_a_month() {
        let days = [(10, 15), (10, 30), (11, 13), (11, 30), (12, 15), (12, 31)];
        let all: Vec<(Date, i64)> = days
            .iter()
            .map(|(m, d)| (date(2026, *m, *d), 200_000))
            .collect();
        let found = rhythms(&paid(&all));
        assert_eq!(found.len(), 2);
        assert!(
            found
                .iter()
                .all(|(every, h)| *every == Every::Month && h.len() == 3)
        );
    }

    #[test]
    fn a_bonus_does_not_hide_the_pay() {
        let start = date(2026, 10, 2);
        let mut all: Vec<(Date, i64)> = (0..6)
            .map(|n| (start.saturating_add((14 * n).days()), 200_000))
            .collect();
        all.insert(3, (date(2026, 11, 6), 900_000));
        let found = rhythms(&paid(&all));
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].0, found[0].1.len()), (Every::TwoWeeks, 6));
        // Random deposits aren't regular.
        let odd = [
            (date(2026, 10, 2), 5_000),
            (date(2026, 10, 9), 90_000),
            (date(2026, 12, 1), 700),
        ];
        assert!(rhythms(&paid(&odd)).is_empty());
    }

    #[test]
    fn a_day_adds_up_what_is_due() {
        let today = date(2026, 12, 26);
        let bill = |day, minor| Move {
            day,
            minor,
            name: "Bill".into(),
            look: "repeat".into(),
            reason: Reason::Bill(1),
            about: false,
            other: None,
        };
        let account = Account {
            id: 1,
            name: "Checking".into(),
            kind: Kind::Checking,
            currency: Currency::USD,
            known: today,
            opening: 100_000,
            // One is late, and one is due today but hasn't come.
            moves: vec![
                bill(date(2026, 12, 24), -10_000),
                bill(today, -20_000),
                bill(date(2026, 12, 28), -90_000),
                bill(date(2026, 12, 29), 500_000),
            ],
            has_balance: true,
            past: vec![],
            once: vec![],
            everyday: (1_000, 10),
        };
        let days: Vec<i64> = account
            .days(today, date(2026, 12, 29))
            .iter()
            .map(|d| d.1)
            .collect();
        assert_eq!(days, [100_000, 69_900, -20_200, 479_700]);
        let lowest = account.lowest(today, date(2026, 12, 29));
        assert_eq!(lowest, Some((date(2026, 12, 28), -20_200)));
        assert_eq!(
            account.days(date(2026, 12, 28), date(2026, 12, 28)).len(),
            1
        );
    }
}
