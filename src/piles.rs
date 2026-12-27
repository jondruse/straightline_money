//! The two piles that income goes into: what is allocated, and what is there to spend.
//!
//! They start over on every payday. The spending pile is the income since then, minus what is
//! allocated until the next payday: bills, rent, subscriptions and planned savings. Every other
//! purchase counts down from it.

use anyhow::Result;
use jiff::{ToSpan, civil::Date};
use sqlx::{QueryBuilder, Sqlite, SqlitePool};

use crate::{
    accounts::{self, Kind},
    categories::{self, Category},
    cycles::days_between,
    forecast::{self, Account, Move, Reason},
    goals::{self, Goal},
    money::{Currency, Money},
    months,
    recurring::{self, Item, State},
    transactions::FLOW,
};

/// How far to look for the next payday.
const FARTHEST_PAYDAY: i64 = 45;
/// Who pays most is decided by this many days.
const PAY_DAYS: i64 = 100;
/// What goals need is known for a month, and counted by the day.
const MONTH_DAYS: i64 = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    Paid,
    /// It should have been paid by now, but can still come.
    Late,
    Due,
    /// Savings without a day of their own.
    Anytime,
}

/// One thing in the allocated pile.
#[derive(Clone, Debug)]
pub struct Allocated {
    /// Its ID, if it's a recurring payment.
    pub item: Option<i64>,
    /// The goal it's for, if it's for one.
    pub goal: Option<i64>,
    pub name: String,
    pub look: String,
    pub day: Date,
    pub when: When,
    /// What it takes. Money that comes back from savings is negative.
    pub minor: i64,
    pub about: bool,
}

impl Allocated {
    pub fn is_paid(&self) -> bool {
        self.when == When::Paid
    }
}

/// From one payday until the day before the next.
pub struct Period {
    pub currency: Currency,
    pub start: Date,
    /// The last day.
    pub end: Date,
    /// Whether it follows paydays. It follows months if no regular pay was found.
    pub by_pay: bool,
    /// The payday after it.
    pub next_pay: Option<Date>,
    /// What came in: the day, the payee, and how much.
    pub income: Vec<(Date, String, i64)>,
    /// By day, with savings without a day last.
    pub allocated: Vec<Allocated>,
    /// What was spent from the other pile, by category, the largest first.
    pub spent: Vec<(Option<Category>, i64)>,
}

impl Period {
    pub fn money(&self, minor: impl std::borrow::Borrow<i64>) -> Money {
        Money::new(*minor.borrow(), self.currency)
    }

    pub fn came_in(&self) -> i64 {
        self.income
            .iter()
            .fold(0, |sum, (.., minor)| sum.saturating_add(*minor))
    }

    pub fn total_allocated(&self) -> i64 {
        let all = self.allocated.iter();
        all.fold(0, |sum, a| sum.saturating_add(a.minor))
    }

    /// The part of the allocated pile that hasn't gone out yet.
    pub fn still_due(&self) -> i64 {
        let open = self.allocated.iter().filter(|a| !a.is_paid());
        open.fold(0, |sum, a| sum.saturating_add(a.minor))
    }

    /// Whether some of the allocated amounts are estimates.
    pub fn is_about(&self) -> bool {
        self.allocated.iter().any(|a| a.about)
    }

    /// The whole spending pile, before anything was spent.
    pub fn to_spend(&self) -> i64 {
        self.came_in().saturating_sub(self.total_allocated())
    }

    pub fn total_spent(&self) -> i64 {
        let all = self.spent.iter();
        all.fold(0, |sum, (_, minor)| sum.saturating_add(*minor))
    }

    pub fn left(&self) -> i64 {
        self.to_spend().saturating_sub(self.total_spent())
    }

    /// The days that are left, with today.
    pub fn days_left(&self, today: impl std::borrow::Borrow<Date>) -> i64 {
        (days_between(*today.borrow(), self.end) + 1).max(0)
    }

    /// What is left for each of those days.
    pub fn a_day(&self, today: impl std::borrow::Borrow<Date>) -> Option<Money> {
        let days = self.days_left(today);
        (days > 0 && self.left() > 0).then(|| self.money(self.left() / days))
    }

    /// Whether the next pay should have come by now.
    pub fn is_pay_late(&self, today: impl std::borrow::Borrow<Date>) -> bool {
        self.next_pay.is_some_and(|day| day < *today.borrow())
    }
}

struct Row {
    day: Date,
    account: i64,
    comes_in: bool,
    category: Option<i64>,
    item: Option<i64>,
    payee: String,
    minor: i64,
}

/// Everything the piles are made of. One load answers for any period.
pub struct Piles {
    pub currency: Currency,
    today: Date,
    rows: Vec<Row>,
    items: Vec<Item>,
    goals: Vec<Goal>,
    categories: Vec<Category>,
    /// The accounts that income goes into and is spent from.
    counted: Vec<Account>,
    /// The goals whose account gets regular transfers.
    covered: Vec<i64>,
    by_pay: bool,
    next_pay: Option<Date>,
    /// The first day of each period, oldest first. There is always one.
    starts: Vec<Date>,
}

impl Piles {
    pub async fn load(db: &SqlitePool, today: Date) -> Result<Self> {
        let currency = accounts::main_currency(db).await?;
        let mut items = recurring::load(db).await?;
        items.retain(|i| i.currency == currency);
        let far = today.saturating_add(FARTHEST_PAYDAY.days());
        let mut all = forecast::load_all(db, &items, today, far).await?;
        all.retain(|a| a.currency == currency);
        items.retain(|i| matches!(i.state, State::Active | State::Cancelled));
        let mut goals = goals::load(db, today).await?;
        goals.retain(|g| g.currency == currency);
        let gets_transfers = |goal: &&Goal| {
            let id = goal.account.as_ref().map(|(id, _)| *id);
            let mut accounts = all.iter().filter(|a| Some(a.id) == id);
            accounts.any(|a| {
                let mut moves = a.moves.iter();
                moves.any(|m| m.reason == Reason::Transfer && m.minor > 0)
            })
        };
        let covered = goals.iter().filter(gets_transfers).map(|g| g.id).collect();
        // Money in a goal's own account is put away. Savings only count if there's no checking.
        let is_kept = |id: i64| {
            let mut on = goals.iter().filter_map(|g| g.account.as_ref());
            on.any(|(account, _)| *account == id)
        };
        all.retain(|a| !is_kept(a.id));
        let has_checking = all.iter().any(|a| a.kind == Kind::Checking);
        all.retain(|a| a.kind == Kind::Checking || !has_checking);

        let rows = rows(db, currency).await?;
        let (mut starts, next_pay) = paydays(&all, today);
        let by_pay = !starts.is_empty() && next_pay.is_some();
        if !by_pay {
            let this = months::first(today);
            let oldest = rows.first().map_or(this, |r| months::first(r.day));
            let mut months: Vec<Date> = (0..)
                .map(|n| this.saturating_sub(n.months()))
                .take_while(|month| *month >= oldest)
                .collect();
            months.reverse();
            starts = if months.is_empty() {
                vec![this]
            } else {
                months
            };
        }
        Ok(Self {
            currency,
            today,
            rows,
            items,
            goals,
            categories: categories::all(db).await?,
            counted: all,
            covered,
            by_pay,
            next_pay: next_pay.filter(|_| by_pay),
            starts,
        })
    }

    /// The period with today in it.
    pub fn now(&self) -> Period {
        self.period(self.starts.len() - 1)
    }

    /// The period that starts on a day, with its neighbors. The latest one if none does.
    pub fn from(&self, start: Option<Date>) -> (Period, Option<Date>, Option<Date>) {
        let place = self.starts.iter().position(|day| Some(*day) == start);
        let place = place.unwrap_or(self.starts.len() - 1);
        let before = place.checked_sub(1).map(|p| self.starts[p]);
        (
            self.period(place),
            before,
            self.starts.get(place + 1).copied(),
        )
    }

    /// The newest day that the accounts have news from, if that's not today.
    pub fn old(&self) -> Option<Date> {
        let known = self.counted.iter().map(|a| a.known).min();
        known.filter(|day| *day < self.today)
    }

    /// What the accounts hold, if all of them say so.
    pub fn held(&self) -> Option<i64> {
        let knows = !self.counted.is_empty() && self.counted.iter().all(|a| a.has_balance);
        let all = self.counted.iter();
        knows.then(|| all.fold(0_i64, |sum, a| sum.saturating_add(a.opening)))
    }

    fn period(&self, place: usize) -> Period {
        let start = self.starts[place];
        let next = self.starts.get(place + 1).copied();
        let is_now = next.is_none();
        let end = match next.or(self.next_pay) {
            // Until late pay arrives, the period goes on.
            Some(day) if is_now => day.saturating_sub(1.day()).max(self.today),
            Some(day) => day.saturating_sub(1.day()),
            None => start.last_of_month(),
        };
        let mine = || {
            let rows = self.rows.iter();
            rows.filter(move |r| (start..=end).contains(&r.day))
        };
        let is_counted = |r: &&Row| self.counted.iter().any(|a| a.id == r.account);
        let income = mine().filter(|r| r.comes_in).filter(is_counted);
        let mut spent: Vec<(Option<Category>, i64)> = Vec::new();
        let is_item = |r: &Row| self.items.iter().any(|i| Some(i.id) == r.item);
        for row in mine().filter(|r| !r.comes_in && !is_item(r)) {
            let same = |c: &Option<Category>| c.as_ref().map(|c| c.id) == row.category;
            match spent.iter_mut().find(|(c, _)| same(c)) {
                Some((_, sum)) => *sum = sum.saturating_sub(row.minor),
                None => {
                    let mut all = self.categories.iter();
                    let category = all.find(|c| Some(c.id) == row.category);
                    spent.push((category.cloned(), row.minor.saturating_neg()));
                }
            }
        }
        spent.retain(|(_, minor)| *minor != 0);
        spent.sort_by_key(|(_, minor)| minor.saturating_neg());
        let mut allocated = self.payments(start, end, is_now);
        allocated.extend(self.transfers(start, end, is_now));
        allocated.sort_by(|a, b| (a.day, &a.name).cmp(&(b.day, &b.name)));
        if is_now {
            allocated.extend(self.shares(start, end));
        }
        Period {
            currency: self.currency,
            start,
            end,
            by_pay: self.by_pay,
            next_pay: next.or(self.next_pay),
            income: income
                .map(|r| (r.day, categories::payee_stem(&r.payee), r.minor))
                .collect(),
            allocated,
            spent,
        }
    }

    /// Recurring payments, whichever account or card pays them.
    fn payments(&self, start: Date, end: Date, is_now: bool) -> Vec<Allocated> {
        let mut found = Vec::new();
        for item in &self.items {
            let make = |day, minor, when| Allocated {
                item: Some(item.id),
                goal: None,
                name: item.name.clone(),
                look: item.look().to_owned(),
                day,
                when,
                minor,
                about: when != When::Paid && item.varies(),
            };
            let paid = item.charges_in(start, end);
            found.extend(paid.map(|c| make(c.day, c.cents, When::Paid)));
            if is_now {
                let late = item.late(self.today).into_iter();
                found.extend(late.map(|day| make(day, item.cents(), When::Late)));
                let due = item.due(self.today.max(start), end).into_iter();
                found.extend(due.map(|day| make(day, item.cents(), When::Due)));
            }
        }
        found
    }

    /// Regular transfers to and from savings.
    fn transfers(&self, start: Date, end: Date, is_now: bool) -> Vec<Allocated> {
        let mut found: Vec<(i64, Allocated)> = Vec::new();
        for account in &self.counted {
            let past = account.past.iter().map(|m| (m, When::Paid));
            let past = past.filter(|(m, _)| m.day >= start);
            let due = account.moves.iter().filter(|_| is_now).map(|m| {
                let is_late = m.day < self.today;
                (m, if is_late { When::Late } else { When::Due })
            });
            let all = past.chain(due);
            for (m, when) in all.filter(|(m, _)| m.reason == Reason::Transfer && m.day <= end) {
                let one = Allocated {
                    item: None,
                    goal: None,
                    name: m.name.clone(),
                    look: m.look.clone(),
                    day: m.day,
                    when,
                    minor: m.minor.saturating_neg(),
                    about: m.about,
                };
                // A move between two of these accounts takes nothing away.
                let other = found.iter().position(|(id, o)| {
                    *id != account.id
                        && o.minor == one.minor.saturating_neg()
                        && days_between(o.day, one.day).abs() <= 5
                });
                match other {
                    Some(place) => drop(found.remove(place)),
                    None => found.push((account.id, one)),
                }
            }
        }
        found.into_iter().map(|(_, one)| one).collect()
    }

    /// What to put aside for goals that have a date. A goal whose account gets a regular
    /// transfer is left out, because the transfer is there already.
    fn shares(&self, start: Date, end: Date) -> Vec<Allocated> {
        let days = i128::from(days_between(start, end) + 1);
        let open = self.goals.iter().filter(|g| !self.covered.contains(&g.id));
        open.filter_map(|goal| {
            let a_month = i128::from(goal.needed(self.today)?);
            let share = i64::try_from(a_month * days / i128::from(MONTH_DAYS));
            Some(Allocated {
                item: None,
                goal: Some(goal.id),
                name: goal.name.clone(),
                look: "goal".into(),
                day: end,
                when: When::Anytime,
                minor: share.unwrap_or(i64::MAX).min(goal.remaining()),
                about: true,
            })
        })
        .collect()
    }
}

async fn rows(db: &SqlitePool, currency: Currency) -> Result<Vec<Row>> {
    let mut query = QueryBuilder::<Sqlite>::new("SELECT t.day, t.account_id, ");
    query.push(FLOW).push(
        " AS flow, t.category_id, t.recurring_id, t.description, t.amount
         FROM transactions t JOIN accounts a ON a.id = t.account_id
         LEFT JOIN categories c ON c.id = t.category_id
         WHERE a.tracked = 1 AND t.gone_at IS NULL AND flow IS NOT NULL AND t.currency = ",
    );
    query
        .push_bind(currency.code().to_owned())
        .push(" ORDER BY t.day, t.id");
    type Found = (String, i64, String, Option<i64>, Option<i64>, String, i64);
    let found: Vec<Found> = query.build_query_as().fetch_all(db).await?;
    let read = |(day, account, flow, category, item, payee, minor): Found| {
        Ok(Row {
            day: day.parse()?,
            account,
            comes_in: flow == "in",
            category,
            item,
            payee,
            minor,
        })
    };
    found.into_iter().map(read).collect()
}

/// The days that the main pay came, and when it comes next. With more than one regular income,
/// the one that brings the most decides.
fn paydays(counted: &[Account], today: Date) -> (Vec<Date>, Option<Date>) {
    let pay = |m: &&Move| m.reason == Reason::Income;
    let past = || counted.iter().flat_map(|a| &a.past).filter(pay);
    let coming = || counted.iter().flat_map(|a| &a.moves).filter(pay);
    let last = today.saturating_add(FARTHEST_PAYDAY.days());
    let next_of = |name: &str| {
        let mine = coming().filter(|m| m.name.eq_ignore_ascii_case(name));
        mine.map(|m| m.day).min().filter(|day| *day <= last)
    };
    let brings = |name: &str| {
        let since = today.saturating_sub(PAY_DAYS.days());
        let mine = past().filter(|m| m.day >= since && m.name.eq_ignore_ascii_case(name));
        mine.fold(0_i64, |sum, m| sum.saturating_add(m.minor))
    };
    let names = coming().map(|m| m.name.as_str());
    let main = names
        .filter(|name| next_of(name).is_some())
        .max_by_key(|name| brings(name));
    let Some(main) = main else {
        return (Vec::new(), None);
    };
    let mine = past().filter(|m| m.day <= today && m.name.eq_ignore_ascii_case(main));
    let mut days: Vec<Date> = mine.map(|m| m.day).collect();
    days.sort();
    days.dedup();
    (days, next_of(main))
}
