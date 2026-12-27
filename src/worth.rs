//! What accounts hold and held on any day. Balances on file come first, and transactions
//! fill in the days between them.

use std::collections::HashMap;

use anyhow::{Context, Result};
use jiff::{ToSpan, civil::Date};
use sqlx::SqlitePool;

use crate::{
    accounts::Kind,
    cycles::days_between,
    money::{Currency, Money},
};

/// Accounts of similar kinds, in the order that people see them.
pub const GROUPS: [(&str, &[Kind]); 5] = [
    ("Cash", &[Kind::Checking, Kind::Savings]),
    ("Credit cards", &[Kind::CreditCard]),
    ("Loans", &[Kind::Loan, Kind::CreditLine, Kind::Mortgage]),
    ("Property", &[Kind::Property]),
    ("Other", &[Kind::Other]),
];

/// The place of a kind in `GROUPS`.
pub fn group(kind: Kind) -> usize {
    let place = GROUPS.iter().position(|(_, kinds)| kinds.contains(&kind));
    place.unwrap_or(GROUPS.len() - 1)
}

pub struct Account {
    pub id: i64,
    pub kind: Kind,
    pub currency: Currency,
    pub tracked: bool,
    /// Whether a provider sends its balance, so that newer transactions are already in it.
    connected: bool,
    /// The balances on file, by day.
    balances: Vec<(Date, i64)>,
    /// The sum of all transactions up to and including a day.
    sums: Vec<(Date, i64)>,
}

impl Account {
    /// Whether its transactions say how its balance changes. Banks don't agree on that for
    /// loans, and a house has none.
    fn adds_up(&self) -> bool {
        !self.kind.is_loan() && self.kind != Kind::Property
    }

    fn sum(&self, day: Date) -> i64 {
        let after = self.sums.partition_point(|(d, _)| *d <= day);
        after.checked_sub(1).map_or(0, |place| self.sums[place].1)
    }

    /// What it held at the end of a day. Before the first thing that is known about it, it
    /// counts as unchanged. Nothing if it never had a balance.
    pub fn on(&self, day: Date) -> Option<i64> {
        let after = self.balances.partition_point(|(d, _)| *d <= day);
        let place = after.checked_sub(1);
        let (known, minor) = self.balances.get(place.unwrap_or(0)).copied()?;
        let is_latest = after == self.balances.len();
        if !self.adds_up() || (place.is_some() && is_latest && self.connected) {
            return Some(minor);
        }
        let moved = self.sum(day).saturating_sub(self.sum(known));
        Some(minor.saturating_add(moved))
    }

    /// What it holds now.
    pub fn latest(&self) -> Option<i64> {
        self.on(Date::MAX)
    }

    /// The first day that anything is known about it.
    pub fn since(&self) -> Option<Date> {
        let balance = self.balances.first()?.0;
        let moved = self.sums.first().map(|(day, _)| *day);
        Some(
            moved
                .filter(|_| self.adds_up())
                .map_or(balance, |d| d.min(balance)),
        )
    }

    /// The last day up to `day` with a balance or a transaction.
    pub fn known_by(&self, day: Date) -> Option<Date> {
        let last = |days: &[(Date, i64)]| {
            let after = days.partition_point(|(d, _)| *d <= day);
            Some(days[after.checked_sub(1)?].0)
        };
        let moved = last(&self.sums).filter(|_| self.adds_up());
        last(&self.balances).max(moved)
    }

    /// The day of its latest balance on file.
    pub fn balance_day(&self) -> Option<Date> {
        self.balances.last().map(|(day, _)| *day)
    }

    /// The balances on file, newest first.
    pub fn on_file(&self) -> Vec<(Date, Money)> {
        let all = self.balances.iter().rev();
        all.map(|(day, minor)| (*day, Money::new(*minor, self.currency)))
            .collect()
    }
}

/// All accounts, by ID.
pub async fn load(db: &SqlitePool) -> Result<Vec<Account>> {
    type Row = (i64, String, bool, String, bool, bool);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, kind, is_credit_line, currency, tracked, connection_id IS NOT NULL
         FROM accounts ORDER BY id",
    )
    .fetch_all(db)
    .await?;
    let balances: Vec<(i64, String, i64)> =
        sqlx::query_as("SELECT account_id, day, amount FROM balances ORDER BY account_id, day")
            .fetch_all(db)
            .await?;
    let moved: Vec<(i64, String, i64)> = sqlx::query_as(
        "SELECT account_id, day, SUM(amount) FROM transactions WHERE gone_at IS NULL
         GROUP BY account_id, day ORDER BY account_id, day",
    )
    .fetch_all(db)
    .await?;
    let sorted = |rows: Vec<(i64, String, i64)>| -> Result<HashMap<i64, Vec<(Date, i64)>>> {
        let mut by_account: HashMap<i64, Vec<(Date, i64)>> = HashMap::new();
        for (id, day, minor) in rows {
            by_account
                .entry(id)
                .or_default()
                .push((day.parse()?, minor));
        }
        Ok(by_account)
    };
    let (mut balances, mut moved) = (sorted(balances)?, sorted(moved)?);
    rows.into_iter()
        .map(|(id, kind, line, currency, tracked, connected)| {
            let kind = Kind::from_stored(&kind, line).context("an account has an unknown kind")?;
            let mut balances = balances.remove(&id).unwrap_or_default();
            if kind.is_loan() {
                // Banks don't agree on the sign of a loan either, so a loan is always a debt.
                for (_, minor) in &mut balances {
                    *minor = -minor.saturating_abs();
                }
            }
            let mut sums = moved.remove(&id).unwrap_or_default();
            let mut sum = 0_i64;
            for (_, minor) in &mut sums {
                sum = sum.saturating_add(*minor);
                *minor = sum;
            }
            Ok(Account {
                id,
                kind,
                currency: currency.parse()?,
                tracked,
                connected,
                balances,
                sums,
            })
        })
        .collect()
}

/// What each group held at the end of a day, in one currency.
pub fn by_group(all: &[Account], currency: Currency, day: Date) -> [i64; GROUPS.len()] {
    let mut groups = [0_i64; GROUPS.len()];
    for account in all.iter().filter(|a| a.tracked && a.currency == currency) {
        let sum = &mut groups[group(account.kind)];
        *sum = sum.saturating_add(account.on(day).unwrap_or(0));
    }
    groups
}

/// What the household owned minus what it owed.
pub fn total(all: &[Account], currency: Currency, day: Date) -> Money {
    let groups = by_group(all, currency, day);
    Money::new(groups.into_iter().fold(0, i64::saturating_add), currency)
}

/// The first day that anything is known about the accounts that count.
pub fn since(all: &[Account], currency: Currency) -> Option<Date> {
    let counted = all.iter().filter(|a| a.tracked && a.currency == currency);
    counted.filter_map(Account::since).min()
}

/// The net worth at the end of some days up to `to`: all of them, or evenly spread ones if
/// there are many. The last day is always there.
pub fn over_time(all: &[Account], currency: Currency, from: Date, to: Date) -> Vec<(Date, i64)> {
    const MOST: i64 = 370;
    let days = days_between(from, to).max(0);
    let step = days / MOST + 1;
    let first = days % step;
    (first..=days)
        .step_by(usize::try_from(step).unwrap_or(1))
        .map(|n| {
            let day = from.saturating_add(n.days());
            (day, total(all, currency, day).minor)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    fn account(kind: Kind, connected: bool) -> Account {
        Account {
            id: 1,
            kind,
            currency: Currency::USD,
            tracked: true,
            connected,
            balances: vec![(date(2026, 12, 10), 1_000), (date(2026, 12, 20), 5_000)],
            // 100 out on the 5th, 300 in on the 12th, 50 out on the 22nd.
            sums: vec![
                (date(2026, 12, 5), -100),
                (date(2026, 12, 12), 200),
                (date(2026, 12, 22), 150),
            ],
        }
    }

    #[test]
    fn transactions_fill_in_the_days_between_balances() {
        let checking = account(Kind::Checking, false);
        let on = |day| checking.on(date(2026, 12, day)).unwrap();
        assert_eq!((on(1), on(4), on(5), on(9)), (1_100, 1_100, 1_000, 1_000));
        assert_eq!((on(10), on(12), on(19)), (1_000, 1_300, 1_300));
        // A balance on file wins, and what comes after it still counts.
        assert_eq!((on(20), on(22)), (5_000, 4_950));
        assert_eq!(checking.latest(), Some(4_950));
        assert_eq!(checking.since(), Some(date(2026, 12, 5)));
    }

    #[test]
    fn a_banks_own_balance_is_the_latest_word() {
        assert_eq!(account(Kind::Checking, true).latest(), Some(5_000));
        // Payments on a loan don't say how much of them was interest.
        let house = account(Kind::Property, false);
        assert_eq!(house.on(date(2026, 12, 15)), Some(1_000));
        assert_eq!(
            (house.latest(), house.since()),
            (Some(5_000), Some(date(2026, 12, 10)))
        );
        let mut empty = account(Kind::Checking, false);
        empty.balances.clear();
        assert_eq!((empty.latest(), empty.since()), (None, None));
    }

    #[test]
    fn long_stretches_have_fewer_points_and_end_on_the_last_day() {
        let all = [account(Kind::Checking, false)];
        let to = date(2026, 12, 26);
        for from in [date(2026, 12, 26), date(2026, 11, 1), date(2019, 3, 7)] {
            let days = over_time(&all, Currency::USD, from, to);
            assert!(days.len() <= 372);
            assert_eq!(days.last(), Some(&(to, 4_950)));
        }
    }
}
