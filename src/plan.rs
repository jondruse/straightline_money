//! The plan for each pay period: how much of the income goes to bills and other recurring
//! payments, how much to save, how much to pay on credit cards and loans, and what is safe to
//! spend until the next payday.
//!
//! It works without anyone sorting transactions. Purchases count on the day they're made, also
//! on a card. So paying a card takes nothing away, except the minimum payment and what people
//! plan to pay on top of it, because only that lowers the balance from before.
//!
//! A loan is different. Each payment to it takes something away, and what people borrow from a
//! credit line does not, because they pay it back over years.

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
    ui, worth,
};

/// How far to look for the next payday.
const FARTHEST_PAYDAY: i64 = 45;
/// Who pays most is decided by this many days.
const PAY_DAYS: i64 = 100;
/// What goals need is known for a month, and counted by the day.
const MONTH_DAYS: i64 = 30;
const YEAR_DAYS: i64 = 365;
/// How far ahead to look for the day that a card or a goal is done.
const FARTHEST_PAYOFF: i64 = 3 * YEAR_DAYS;
/// The same for a loan, in months.
const LONGEST_LOAN: i64 = 40 * 12;
const FARTHEST_GOAL: i64 = 50 * YEAR_DAYS;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    Paid,
    /// It should have been paid by now, but can still come.
    Late,
    Due,
}

/// One thing that income goes to, other than purchases.
#[derive(Clone, Debug)]
pub struct Allocated {
    /// Its ID, if it's a recurring payment.
    pub item: Option<i64>,
    pub name: String,
    pub look: String,
    pub day: Date,
    pub when: When,
    /// What it takes. Money that comes back from savings is negative.
    pub minor: i64,
    pub about: bool,
    /// Whether it happened without a rhythm.
    pub is_once: bool,
}

impl Allocated {
    pub fn is_paid(&self) -> bool {
        self.when == When::Paid
    }
}

/// What people plan for a card or a loan, and what its statement says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CardPlan {
    /// What to pay on top of the minimum and new spending.
    pub extra: i64,
    pub minimum: Option<i64>,
    pub due_day: Option<i8>,
    /// In hundredths of a percent a year.
    pub rate: Option<i64>,
}

/// When the balance from before the period is gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Payoff {
    /// With this period's payments.
    Now,
    Around(Date),
    /// In more than three years for a card, or forty for a loan. Or never.
    Far,
}

/// A credit card in one period. What is owed is positive.
#[derive(Clone, Debug)]
pub struct Card {
    pub id: i64,
    pub name: String,
    /// Before the period started. Nothing if the card has no balance.
    pub before: Option<i64>,
    /// Now, or at the end of a period that is over.
    pub owed: Option<i64>,
    /// Purchases minus refunds, with recurring payments.
    pub bought: i64,
    pub paid: i64,
    pub plan: CardPlan,
    /// When the minimum is due: the first time since the period started.
    pub due: Option<Date>,
    /// Whether that is before the next payday. If not, the next plan pays it.
    pub is_due_now: bool,
}

impl Card {
    /// What was owed before the period. As much as anyone wants to pay if nobody knows.
    fn older(&self) -> i64 {
        self.before.map_or(i64::MAX, |minor| minor.max(0))
    }

    /// Whether there is anything to pay down.
    pub fn has_older(&self) -> bool {
        self.older() > 0
    }

    /// The part of the minimum that this plan pays.
    pub fn minimum(&self) -> i64 {
        let minimum = self.plan.minimum.filter(|_| self.is_due_now);
        minimum.unwrap_or(0).min(self.older())
    }

    /// The most that can go to the balance on top of the minimum.
    pub fn most_extra(&self) -> i64 {
        self.older().saturating_sub(self.minimum())
    }

    pub fn extra(&self) -> i64 {
        self.plan.extra.min(self.most_extra())
    }

    /// What lowers the balance from before the period.
    pub fn pay_down(&self) -> i64 {
        self.minimum().saturating_add(self.extra())
    }

    /// What still has to go to the card: new spending, the minimum and the extra payment.
    pub fn to_send(&self) -> i64 {
        self.bought
            .saturating_add(self.pay_down())
            .saturating_sub(self.paid)
            .max(0)
    }

    /// What was paid on top of new spending and the plan.
    pub fn paid_ahead(&self) -> i64 {
        self.paid
            .saturating_sub(self.bought.max(0))
            .saturating_sub(self.pay_down())
            .max(0)
    }

    /// When the minimum is due, if some of it isn't paid yet.
    pub fn next_due(&self) -> Option<Date> {
        self.due
            .filter(|_| self.minimum() > 0 && self.paid < self.minimum())
    }

    /// When the older balance is gone if people pay as much every time, and pay for new
    /// purchases too. Nothing if there is no rate, or if nothing lowers it.
    pub fn payoff(&self, start: Date, every: i64) -> Option<Payoff> {
        let (rate, before) = (i128::from(self.plan.rate?), self.before?);
        let monthly = self.plan.minimum.zip(self.plan.due_day);
        if self.extra() == 0 && monthly.is_none_or(|(minimum, _)| minimum == 0) {
            return None;
        }
        let every = every.max(1);
        let mut left = i128::from(before);
        for n in 0..=FARTHEST_PAYOFF / every {
            let day = start.saturating_add((n * every).days());
            if n > 0 {
                left += left * rate * i128::from(every) / i128::from(10_000 * YEAR_DAYS);
            }
            left -= i128::from(self.extra());
            if let Some((minimum, due)) = monthly {
                let until = day.saturating_add((every - 1).days());
                let is_due = next_due(due, day) <= until;
                left -= if is_due { i128::from(minimum) } else { 0 };
            }
            if left <= 0 {
                return Some(if n == 0 {
                    Payoff::Now
                } else {
                    Payoff::Around(day)
                });
            }
        }
        Some(Payoff::Far)
    }
}

/// The recurring payment that pays a loan.
#[derive(Clone, Debug)]
pub struct Regular {
    pub item: i64,
    pub name: String,
    pub cents: i64,
    pub about: bool,
    pub a_month: i64,
    pub next: Option<Date>,
}

/// The house that a loan is for.
#[derive(Clone, Debug)]
pub struct Property {
    pub id: i64,
    pub name: String,
    /// Nothing if nobody knows.
    pub value: Option<i64>,
    /// What all loans for it owe together. Nothing if one of them has no balance.
    pub owed: Option<i64>,
}

impl Property {
    /// The part that belongs to the people, and not to the bank.
    pub fn owned(&self) -> Option<i64> {
        Some(self.value?.saturating_sub(self.owed?))
    }
}

/// A loan, a mortgage or a credit line in one period. What is owed is positive.
#[derive(Clone, Debug)]
pub struct Loan {
    pub id: i64,
    pub name: String,
    pub kind: Kind,
    pub before: Option<i64>,
    pub owed: Option<i64>,
    /// What people want to pay in addition. The minimum and the due day only count if no
    /// recurring payment pays this loan.
    pub plan: CardPlan,
    pub regular: Option<Regular>,
    /// The payments of that recurring payment, by day.
    pub payments: Vec<Allocated>,
    /// All other payments.
    pub paid_once: i64,
    /// What was borrowed from a credit line. It's in the balance, and takes nothing away.
    pub borrowed: i64,
    /// The part of it that went to the accounts that this plan is about.
    pub drawn: i64,
    pub due: Option<Date>,
    pub is_due_now: bool,
    pub property: Option<Property>,
}

impl Loan {
    fn older(&self) -> i64 {
        self.before.map_or(i64::MAX, |minor| minor.max(0))
    }

    /// What the recurring payment takes in this period.
    pub fn regular_cost(&self) -> i64 {
        let all = self.payments.iter();
        all.fold(0, |sum, a| sum.saturating_add(a.minor))
    }

    /// The part of the minimum that this plan pays.
    pub fn minimum(&self) -> i64 {
        let is_typed = self.regular.is_none() && self.payments.is_empty();
        let minimum = self.plan.minimum.filter(|_| is_typed && self.is_due_now);
        minimum.unwrap_or(0).min(self.older())
    }

    pub fn most_extra(&self) -> i64 {
        let regular = self.regular_cost().max(0).saturating_add(self.minimum());
        self.older().saturating_sub(regular).max(0)
    }

    pub fn extra(&self) -> i64 {
        self.plan.extra.min(self.most_extra())
    }

    /// What should go to it, other than the recurring payment.
    fn planned(&self) -> i64 {
        self.minimum().saturating_add(self.extra())
    }

    /// What it takes from the income. What was paid is gone, even if that's more than the plan.
    pub fn cost(&self) -> i64 {
        self.regular_cost()
            .saturating_add(self.planned().max(self.paid_once))
            .saturating_sub(self.drawn)
    }

    /// What was paid already.
    pub fn paid(&self) -> i64 {
        let paid = self.payments.iter().filter(|a| a.is_paid());
        paid.fold(self.paid_once, |sum, a| sum.saturating_add(a.minor))
    }

    pub fn to_send(&self) -> i64 {
        let open = self.payments.iter().filter(|a| !a.is_paid());
        open.fold(
            self.planned().saturating_sub(self.paid_once).max(0),
            |sum, a| sum.saturating_add(a.minor),
        )
    }

    /// The first day that something is due, of what isn't paid yet.
    pub fn next_due(&self) -> Option<Date> {
        let open = self.payments.iter().filter(|a| !a.is_paid());
        let typed = self.due.filter(|_| self.minimum() > self.paid_once);
        open.map(|a| a.day).chain(typed).min()
    }

    /// When it's paid off if people pay as much every time, and all of it goes to the loan.
    /// Nothing if there is no rate, or no payment.
    pub fn payoff(&self, today: Date, every: i64) -> Option<Payoff> {
        let (rate, owed) = (i128::from(self.plan.rate?), i128::from(self.owed?));
        let regular = match &self.regular {
            Some(regular) => regular.a_month,
            None => self.plan.minimum.unwrap_or(0),
        };
        let extra = i128::from(self.extra()) * i128::from(YEAR_DAYS);
        let a_month = i128::from(regular) + extra / i128::from(12 * every.max(1));
        if a_month <= 0 || owed <= 0 {
            return None;
        }
        let mut left = owed;
        for month in 1..=LONGEST_LOAN {
            left += left * rate / (12 * 10_000);
            left -= a_month;
            if left <= 0 {
                return Some(Payoff::Around(today.saturating_add(month.months())));
            }
        }
        Some(Payoff::Far)
    }
}

/// The first time that a day of the month comes, from a day on. The 31st is the last day of
/// a shorter month.
fn next_due(due_day: i8, from: Date) -> Date {
    let in_month = |month: Date| {
        let last = month.last_of_month();
        let day = last.with().day(due_day.clamp(1, last.day())).build();
        day.unwrap_or(last)
    };
    let day = in_month(from);
    if day >= from {
        day
    } else {
        in_month(from.first_of_month().saturating_add(1.month()))
    }
}

/// How a goal is going.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pace {
    Reached,
    /// Nothing goes to it.
    Nothing,
    /// When it's full if people save as much every time. Nothing if that takes forever.
    Full(Option<Date>),
    OnTrack(Date),
    /// What to save each time to get there by its date.
    Behind(i64, Date),
    /// Its date has passed.
    Late,
}

/// A goal in one period.
#[derive(Clone, Debug)]
pub struct Fund {
    pub goal: Goal,
    /// Transfers to and from its account, by day.
    pub moves: Vec<Allocated>,
    /// What people wrote down, if they keep count by hand.
    entered: i64,
    /// Whether regular transfers fill it, so that there is nothing to choose.
    pub is_covered: bool,
    /// What it takes to reach the goal in time.
    usual: i64,
    chosen: Option<i64>,
}

impl Fund {
    /// What already went to it, minus what came back.
    pub fn moved(&self) -> i64 {
        let paid = self.moves.iter().filter(|a| a.is_paid());
        paid.fold(self.entered, |sum, a| sum.saturating_add(a.minor))
    }

    /// What people want to put in it in this period.
    pub fn planned(&self) -> i64 {
        self.chosen.unwrap_or(self.usual)
    }

    /// The same amount goes on by itself if nobody chose another one.
    pub fn is_usual(&self, minor: i64) -> bool {
        self.chosen.is_none() && minor == self.usual
    }

    /// What it takes from the income. What was moved is gone, even if that's more.
    pub fn cost(&self) -> i64 {
        let moved = self.moved();
        if self.is_covered {
            let all = self.moves.iter();
            return all.fold(0, |sum, a| sum.saturating_add(a.minor));
        }
        if moved < 0 {
            moved.saturating_add(self.planned())
        } else {
            moved.max(self.planned())
        }
    }

    pub fn pace(&self, start: Date, every: i64) -> Pace {
        if self.goal.remaining() == 0 {
            return Pace::Reached;
        }
        let (every, amount) = (every.max(1), self.cost());
        // Every payday from the first day of this period, so with what was moved already.
        let left = self.goal.remaining().saturating_add(self.moved().max(0));
        let times = |amount: i64| left / amount + i64::from(left % amount > 0);
        let full = (amount > 0).then(|| (times(amount) - 1).saturating_mul(every));
        let full = full.filter(|days| *days <= FARTHEST_GOAL);
        let full = full.map(|days| start.saturating_add(days.days()));
        match self.goal.by_day {
            _ if amount <= 0 => Pace::Nothing,
            None => Pace::Full(full),
            Some(by) if by < start => Pace::Late,
            Some(by) => match full.filter(|day| *day <= by) {
                Some(day) => Pace::OnTrack(day),
                None => Pace::Behind(times(days_between(start, by) / every + 1), by),
            },
        }
    }
}

/// A first and a last day.
pub type Days = (Date, Date);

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
    /// What should come in then, and whether that's an estimate.
    pub next_income: Option<(i64, bool)>,
    /// The accounts that income goes into and is spent from.
    pub accounts: Vec<(i64, String)>,
    /// Whether those are checking accounts. They are savings if there is no checking.
    pub is_checking: bool,
    /// What came in: the day, the payee, and how much.
    pub income: Vec<(Date, String, i64)>,
    /// Recurring payments by day, whatever pays for them.
    pub allocated: Vec<Allocated>,
    /// Transfers to savings by day, except the ones to a goal's own account.
    pub savings: Vec<Allocated>,
    pub funds: Vec<Fund>,
    pub cards: Vec<Card>,
    pub loans: Vec<Loan>,
    /// What to save in all. It only counts without goals, which have their own amounts.
    pub chosen_saving: Option<i64>,
    /// What the accounts hold, if all of them say so and the period isn't over.
    pub held: Option<i64>,
    /// What they held before it started.
    pub held_before: Option<i64>,
    /// What they held at the end of each day until today. Empty if nobody knows.
    pub balances: Vec<i64>,
    /// All other purchases by category, the largest first.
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

    /// The part of it that hasn't gone out yet.
    pub fn still_due(&self) -> i64 {
        let open = self.allocated.iter().filter(|a| !a.is_paid());
        open.fold(0, |sum, a| sum.saturating_add(a.minor))
    }

    /// Whether some of the allocated amounts are estimates.
    pub fn is_about(&self) -> bool {
        let to_loans = self.loans.iter().flat_map(|l| &l.payments);
        self.allocated.iter().chain(to_loans).any(|a| a.about)
    }

    /// How many days there are from one payday to the next.
    pub fn every(&self) -> i64 {
        let next = self.next_pay.filter(|_| self.by_pay);
        next.map_or(MONTH_DAYS, |day| days_between(self.start, day).max(1))
    }

    /// What goes to savings, and the part of it that was moved already.
    fn savings_so_far(&self) -> (i64, i64) {
        let sum = |keep: &dyn Fn(&&Allocated) -> bool| {
            let all = self.savings.iter().filter(keep);
            all.fold(0_i64, |sum, a| sum.saturating_add(a.minor))
        };
        let paid = sum(&|a| a.is_paid());
        if self.funds.is_empty() {
            let all = sum(&|_| true);
            return (
                self.chosen_saving.map_or(all, |minor| minor.max(paid)),
                paid,
            );
        }
        let regular = sum(&|a| !a.is_once);
        let regular_paid = sum(&|a| !a.is_once && a.is_paid());
        let once = sum(&|a| a.is_once);
        let (once, back) = (once.max(0), once.min(0));
        // A transfer without a rhythm is how people fill a goal that has no account here. So
        // it, the plan and what they wrote down are the same money.
        let by_hand = || self.funds.iter().filter(|f| f.goal.account.is_none());
        let planned = by_hand().fold(0_i64, |sum, f| sum.saturating_add(f.planned()));
        let entered = by_hand().fold(0_i64, |sum, f| sum.saturating_add(f.entered));
        let all = regular.saturating_add(planned.max(once)).max(entered);
        let moved = all.saturating_sub(regular).min(once.max(entered)).max(0);
        let moved = regular_paid.saturating_add(moved);
        let own = self.funds.iter().filter(|f| f.goal.account.is_some());
        own.fold(
            (all.saturating_add(back), moved.saturating_add(back)),
            |(all, moved), f| {
                (
                    all.saturating_add(f.cost()),
                    moved.saturating_add(f.moved()),
                )
            },
        )
    }

    /// What goes to savings. What was moved is gone, even if that's more than the plan.
    pub fn saving(&self) -> i64 {
        self.savings_so_far().0
    }

    /// What already went to savings, minus what came back.
    pub fn saved(&self) -> i64 {
        self.savings_so_far().1
    }

    pub fn to_save(&self) -> i64 {
        let (all, moved) = self.savings_so_far();
        all.saturating_sub(moved).max(0)
    }

    /// What the cards and loans owe now. Nothing if one of them has no balance.
    pub fn owed(&self) -> Option<i64> {
        let loans = self.loans.iter().map(|l| l.owed);
        self.cards.iter().map(|c| c.owed).chain(loans).sum()
    }

    /// "2 cards and 1 loan"
    pub fn debt_words(&self) -> String {
        let words = [(self.cards.len(), "card"), (self.loans.len(), "loan")];
        let words = words.into_iter().filter(|(count, _)| *count > 0);
        let words: Vec<String> = words.map(|(n, word)| ui::counted(n, word)).collect();
        words.join(" and ")
    }

    /// What goes to loans, and what lowers the balances that cards had before the period.
    pub fn pay_down(&self) -> i64 {
        let cards = self.cards.iter().map(Card::pay_down);
        let all = cards.chain(self.loans.iter().map(Loan::cost));
        all.fold(0, i64::saturating_add)
    }

    /// What still has to go to the cards and loans.
    pub fn to_pay_cards(&self) -> i64 {
        let cards = self.cards.iter().map(Card::to_send);
        let all = cards.chain(self.loans.iter().map(Loan::to_send));
        all.fold(0, i64::saturating_add)
    }

    /// What is left of the income after bills and other recurring payments.
    pub fn after_bills(&self) -> i64 {
        self.came_in().saturating_sub(self.total_allocated())
    }

    /// What is left after the cards and loans too.
    pub fn after_cards(&self) -> i64 {
        self.after_bills().saturating_sub(self.pay_down())
    }

    /// What there is for all other purchases, before the first one.
    pub fn to_spend(&self) -> i64 {
        self.after_cards().saturating_sub(self.saving())
    }

    /// What is left of that.
    pub fn planned_left(&self) -> i64 {
        self.to_spend().saturating_sub(self.total_spent())
    }

    /// What the accounts have left after everything that still has to go out.
    pub fn cash_left(&self) -> Option<i64> {
        Some(
            self.held?
                .saturating_sub(self.still_due())
                .saturating_sub(self.to_save())
                .saturating_sub(self.to_pay_cards()),
        )
    }

    /// How much less the accounts have than the plan says is left.
    pub fn short(&self) -> i64 {
        let cash = self.cash_left().unwrap_or(i64::MAX);
        self.planned_left().saturating_sub(cash).max(0)
    }

    /// What is safe to spend until the next payday.
    pub fn left(&self) -> i64 {
        self.planned_left().saturating_sub(self.short())
    }

    pub fn total_spent(&self) -> i64 {
        let all = self.spent.iter();
        all.fold(0, |sum, (_, minor)| sum.saturating_add(*minor))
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
    /// The loan that it pays.
    loan: Option<i64>,
    payee: String,
    minor: i64,
}

/// A day of one card.
struct CardRow {
    day: Date,
    account: i64,
    bought: i64,
    paid: i64,
}

/// Everything that plans are made of. One load answers for any period.
pub struct Plan {
    pub currency: Currency,
    today: Date,
    rows: Vec<Row>,
    items: Vec<Item>,
    goals: Vec<Goal>,
    categories: Vec<Category>,
    cards: Vec<(worth::Account, String)>,
    card_rows: Vec<CardRow>,
    loans: Vec<(worth::Account, accounts::Listed)>,
    /// What was borrowed from credit lines: the account, the day and how much.
    borrowed: Vec<(i64, Date, i64)>,
    /// The houses of those loans, with their names.
    properties: Vec<(worth::Account, String)>,
    /// What people chose, by the day it starts on.
    savings: Vec<(Date, Option<i64>)>,
    card_plans: Vec<(Date, i64, CardPlan)>,
    goal_plans: Vec<(Date, i64, Option<i64>)>,
    /// What people wrote down for goals: the goal, the day and how much.
    entries: Vec<(i64, Date, i64)>,
    /// The accounts that income goes into and is spent from.
    counted: Vec<Account>,
    /// What those hold on any day.
    held: Vec<worth::Account>,
    by_pay: bool,
    next_pay: Option<Date>,
    next_income: Option<(i64, bool)>,
    /// All paydays that are close, with the next one first.
    coming_pay: Vec<Date>,
    /// The first day of each period, oldest first. There is always one.
    starts: Vec<Date>,
}

impl Plan {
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
        // Money in a goal's own account is put away. Savings only count if there's no checking.
        let is_kept = |id: i64| {
            let mut on = goals.iter().filter_map(|g| g.account.as_ref());
            on.any(|(account, _)| *account == id)
        };
        all.retain(|a| !is_kept(a.id));
        let has_checking = all.iter().any(|a| a.kind == Kind::Checking);
        all.retain(|a| a.kind == Kind::Checking || !has_checking);

        let rows = rows(db, currency).await?;
        let (mut starts, coming) = paydays(&all, today);
        let next = coming.first().copied();
        let next_pay = next.map(|(day, ..)| day);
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
        let (mut cards, mut held) = (Vec::new(), Vec::new());
        let (mut loans, mut properties) = (Vec::new(), Vec::new());
        let mut names = accounts::list(db).await?;
        names.retain(|a| a.currency == currency);
        let homes: Vec<i64> = names.iter().filter_map(|a| a.property).collect();
        for card in worth::load(db).await? {
            let place = names.iter().position(|a| a.id == card.id);
            if let Some(place) = place.filter(|_| card.kind == Kind::CreditCard) {
                cards.push((card, names[place].name.clone()));
            } else if let Some(place) = place.filter(|_| card.kind.is_loan()) {
                loans.push((card, names.remove(place)));
            } else if let Some(place) = place.filter(|_| homes.contains(&card.id)) {
                properties.push((card, names[place].name.clone()));
            } else if all.iter().any(|a| a.id == card.id) {
                held.push(card);
            }
        }
        Ok(Self {
            cards,
            card_rows: card_rows(db, currency).await?,
            loans,
            borrowed: borrowed(db, currency).await?,
            properties,
            savings: chosen_savings(db, currency).await?,
            card_plans: card_plans(db).await?,
            goal_plans: goal_plans(db).await?,
            entries: entries(db, &goals).await?,
            currency,
            today,
            rows,
            items,
            goals,
            categories: categories::all(db).await?,
            counted: all,
            held,
            by_pay,
            next_pay: next_pay.filter(|_| by_pay),
            next_income: next
                .filter(|_| by_pay)
                .map(|(_, minor, about)| (minor, about)),
            coming_pay: coming.iter().map(|c| c.0).filter(|_| by_pay).collect(),
            starts,
        })
    }

    /// The period with today in it.
    pub fn now(&self) -> Period {
        self.period(self.starts.len() - 1)
    }

    /// The period that starts on a day, with the first and last days of its neighbors. The latest
    /// one if none does.
    pub fn from(&self, start: Option<Date>) -> (Period, Option<Days>, Option<Days>) {
        let place = self.starts.iter().position(|day| Some(*day) == start);
        let place = place.unwrap_or(self.starts.len() - 1);
        let days = |place: usize| {
            let start = self.starts.get(place)?;
            Some((*start, self.end(place)))
        };
        let before = place.checked_sub(1).and_then(days);
        (self.period(place), before, days(place + 1))
    }

    /// The first and last day of each period, the newest first.
    pub fn periods(&self) -> Vec<Days> {
        let all = self.starts.iter().enumerate().rev();
        all.map(|(place, start)| (*start, self.end(place)))
            .collect()
    }

    /// Whether income goes into this account, and is spent from it.
    pub fn counts_in(&self, account: i64) -> bool {
        self.counted.iter().any(|a| a.id == account)
    }

    /// Whether income from this payee comes again after a regular time, such as a paycheck.
    pub fn is_regular_income(&self, payee: &str) -> bool {
        let name = categories::payee_stem(payee);
        let mut past = self.counted.iter().flat_map(|a| &a.past);
        past.any(|m| m.reason == Reason::Income && m.name.eq_ignore_ascii_case(&name))
    }

    pub fn is_by_pay(&self) -> bool {
        self.by_pay
    }

    /// The paydays that are close, with the next one first.
    pub fn coming_pay(&self) -> &[Date] {
        &self.coming_pay
    }

    /// The last day of a period.
    fn end(&self, place: usize) -> Date {
        let next = self.starts.get(place + 1).copied();
        match next.or(self.next_pay) {
            // Until late pay arrives, the period goes on.
            Some(day) if next.is_none() => day.saturating_sub(1.day()).max(self.today),
            Some(day) => day.saturating_sub(1.day()),
            None => self.starts[place].last_of_month(),
        }
    }

    /// The newest day that the accounts have news from, if that's not today.
    pub fn old(&self) -> Option<Date> {
        let known = self.counted.iter().map(|a| a.known).min();
        known.filter(|day| *day < self.today)
    }

    /// What the accounts held at the end of a day, if all of them say so.
    fn held_on(&self, day: Date) -> Option<i64> {
        let all = self.held.iter().map(|a| a.on(day));
        all.sum::<Option<i64>>().filter(|_| !self.held.is_empty())
    }

    /// What they hold now.
    fn held(&self) -> Option<i64> {
        let knows = !self.counted.is_empty() && self.counted.iter().all(|a| a.has_balance);
        let all = self.counted.iter();
        knows.then(|| all.fold(0_i64, |sum, a| sum.saturating_add(a.opening)))
    }

    /// What they held at the end of each day until today.
    fn balances(&self, start: Date, end: Date) -> Vec<i64> {
        let days = start
            .series(1.day())
            .take_while(|day| *day <= end.min(self.today));
        let on = |day| match day == self.today {
            true => self.held(),
            false => self.held_on(day),
        };
        days.map(on)
            .collect::<Option<Vec<i64>>>()
            .unwrap_or_default()
    }

    fn period(&self, place: usize) -> Period {
        let start = self.starts[place];
        let is_now = place + 1 == self.starts.len();
        let end = self.end(place);
        let mine = || {
            let rows = self.rows.iter();
            rows.filter(move |r| (start..=end).contains(&r.day))
        };
        let is_counted = |r: &&Row| self.counted.iter().any(|a| a.id == r.account);
        let income = mine().filter(|r| r.comes_in && !r.is_saving());
        let income = income.filter(is_counted);
        let mut spent: Vec<(Option<Category>, i64)> = Vec::new();
        let is_item = |r: &Row| self.items.iter().any(|i| Some(i.id) == r.item);
        let is_loan = |id: Option<i64>| self.loans.iter().any(|(l, _)| Some(l.id) == id);
        let is_purchase =
            |r: &&Row| !r.comes_in && !is_item(r) && !r.is_saving() && !is_loan(r.loan);
        for row in mine().filter(is_purchase) {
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
        let by_day = |a: &Allocated, b: &Allocated| (a.day, &a.name).cmp(&(b.day, &b.name));
        let payments = self.payments(start, end, is_now).into_iter();
        let (to_loans, payments): (Vec<_>, Vec<_>) = payments.partition(|(loan, _)| is_loan(*loan));
        let payments = payments.into_iter().map(|(_, one)| one);
        // A transfer to savings at another bank looks like any other recurring payment.
        let (mut savings, mut allocated): (Vec<_>, Vec<_>) =
            payments.partition(|a| sounds_like_saving(&a.name));
        allocated.sort_by(by_day);
        let (mut to_goals, mut others) = (Vec::new(), Vec::new());
        let mut drawn = Vec::new();
        for (to, one) in self.transfers(start, end, is_now) {
            if let Some(loan) = to.filter(|_| is_loan(to)) {
                // Nobody has to borrow as much again.
                if one.is_paid() {
                    drawn.push((loan, one.minor.saturating_neg()));
                }
                continue;
            }
            let mut goals = self.goals.iter();
            match goals.find(|g| to.is_some() && g.account.as_ref().map(|a| a.0) == to) {
                Some(goal) => to_goals.push((goal.id, one)),
                None => others.push(one),
            }
        }
        savings.extend(others);
        let paid_once: Vec<(i64, i64)> = mine()
            .filter(|r| !r.comes_in && !is_item(r) && is_loan(r.loan))
            .filter_map(|r| Some((r.loan?, r.minor.saturating_neg())))
            .collect();
        let once = mine().filter(|r| !is_item(r) && r.is_saving() && !is_loan(r.loan));
        savings.extend(once.filter(is_counted).map(|r| Allocated {
            item: None,
            name: categories::payee_stem(&r.payee),
            look: "transfer".into(),
            day: r.day,
            when: When::Paid,
            minor: r.minor.saturating_neg(),
            about: false,
            is_once: true,
        }));
        savings.sort_by(by_day);
        let funds = self.funds(start, end, is_now, to_goals);
        let chosen = self.savings.iter().rev().find(|(day, _)| *day <= start);
        Period {
            currency: self.currency,
            start,
            end,
            by_pay: self.by_pay,
            next_pay: self.starts.get(place + 1).copied().or(self.next_pay),
            next_income: self.next_income.filter(|_| is_now),
            accounts: self
                .counted
                .iter()
                .map(|a| (a.id, a.name.clone()))
                .collect(),
            is_checking: self.counted.iter().any(|a| a.kind == Kind::Checking),
            income: income
                .map(|r| (r.day, categories::payee_stem(&r.payee), r.minor))
                .collect(),
            allocated,
            savings,
            funds,
            cards: self.cards_in(start, end),
            loans: self.loans_in((start, end), &to_loans, &paid_once, &drawn),
            chosen_saving: chosen.and_then(|(_, minor)| *minor),
            held: self.held().filter(|_| is_now),
            held_before: self.held_on(start.saturating_sub(1.day())),
            balances: self.balances(start, end),
            spent,
        }
    }

    fn cards_in(&self, start: Date, last: Date) -> Vec<Card> {
        let end = last.min(self.today);
        let all = self.cards.iter().map(|(card, name)| {
            let owed = |day| card.on(day).map(i64::saturating_neg);
            let mine = || {
                let rows = self.card_rows.iter().filter(|r| r.account == card.id);
                rows.filter(|r| (start..=end).contains(&r.day))
            };
            let plan = self.plan_of(card.id, start);
            let due = plan.due_day.map(|day| next_due(day, start));
            Card {
                id: card.id,
                name: name.clone(),
                before: owed(start.saturating_sub(1.day())),
                owed: owed(end),
                bought: mine().fold(0, |sum, r| sum.saturating_add(r.bought)),
                paid: mine().fold(0, |sum, r| sum.saturating_add(r.paid)),
                plan,
                due,
                is_due_now: due.is_some_and(|day| day <= last),
            }
        });
        all.collect()
    }

    /// What people chose for a card or a loan, for the period that starts on a day.
    fn plan_of(&self, account: i64, start: Date) -> CardPlan {
        let mut plans = self.card_plans.iter().rev();
        let plan = plans.find(|(day, id, _)| *id == account && *day <= start);
        plan.map(|(.., plan)| *plan).unwrap_or_default()
    }

    fn loans_in(
        &self,
        (start, last): Days,
        payments: &[(Option<i64>, Allocated)],
        paid_once: &[(i64, i64)],
        drawn: &[(i64, i64)],
    ) -> Vec<Loan> {
        let end = last.min(self.today);
        let sum = |all: &[(i64, i64)], id: i64| {
            let mine = all.iter().filter(|(loan, _)| *loan == id);
            mine.fold(0_i64, |sum, (_, minor)| sum.saturating_add(*minor))
        };
        let owed = |loan: &worth::Account, day| loan.on(day).map(i64::saturating_neg);
        let all = self.loans.iter().map(|(loan, listed)| {
            let plan = self.plan_of(loan.id, start);
            let due = plan.due_day.map(|day| next_due(day, start));
            let mine = |i: &&Item| i.loan.as_ref().is_some_and(|(id, _)| *id == loan.id);
            let mut items = self.items.iter().filter(|i| i.is_active()).filter(mine);
            let regular = items.next().map(|item| Regular {
                item: item.id,
                name: item.name.clone(),
                cents: item.cents(),
                about: item.varies(),
                a_month: items.fold(item.a_month().minor, |sum, i| {
                    sum.saturating_add(i.a_month().minor)
                }),
                next: item.next(self.today),
            });
            let to_it = payments.iter().filter(|(id, _)| *id == Some(loan.id));
            let mut payments: Vec<Allocated> = to_it.map(|(_, a)| a.clone()).collect();
            payments.sort_by_key(|a| a.day);
            let borrowed = self.borrowed.iter();
            let borrowed = borrowed
                .filter(|(id, day, _)| *id == loan.id && (start..=end).contains(day))
                .fold(0_i64, |sum, (.., minor)| sum.saturating_add(*minor));
            let mut homes = self.properties.iter();
            let home = homes.find(|(p, _)| Some(p.id) == listed.property);
            Loan {
                id: loan.id,
                name: listed.name.clone(),
                kind: loan.kind,
                before: owed(loan, start.saturating_sub(1.day())),
                owed: owed(loan, end),
                plan,
                regular,
                payments,
                paid_once: sum(paid_once, loan.id),
                borrowed,
                drawn: sum(drawn, loan.id),
                due,
                is_due_now: due.is_some_and(|day| day <= last),
                property: home.map(|(house, name)| {
                    let all = self.loans.iter();
                    let same = all.filter(|(_, l)| l.property == listed.property);
                    Property {
                        id: house.id,
                        name: name.clone(),
                        value: house.on(end),
                        owed: same.map(|(l, _)| owed(l, end)).sum(),
                    }
                }),
            }
        });
        all.collect()
    }

    /// Recurring payments, whichever account or card pays them, with the loan that each pays.
    fn payments(&self, start: Date, end: Date, is_now: bool) -> Vec<(Option<i64>, Allocated)> {
        let mut found = Vec::new();
        for item in &self.items {
            let loan = item.loan.as_ref().map(|(id, _)| *id);
            let make = |day, minor, when| {
                let one = Allocated {
                    item: Some(item.id),
                    name: item.name.clone(),
                    look: item.look().to_owned(),
                    day,
                    when,
                    minor,
                    about: when != When::Paid && item.varies(),
                    is_once: false,
                };
                (loan, one)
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

    /// Transfers to and from savings, with the account on the other side.
    fn transfers(&self, start: Date, end: Date, is_now: bool) -> Vec<(Option<i64>, Allocated)> {
        let mut found: Vec<(i64, Option<i64>, Allocated)> = Vec::new();
        for account in &self.counted {
            let regular = account.past.iter().map(|m| (m, When::Paid, false));
            let once = account.once.iter().map(|m| (m, When::Paid, true));
            let past = regular.chain(once).filter(|(m, ..)| m.day >= start);
            let due = account.moves.iter().filter(|_| is_now).map(|m| {
                let is_late = m.day < self.today;
                let when = if is_late { When::Late } else { When::Due };
                (m, when, false)
            });
            let all = past.chain(due);
            for (m, when, is_once) in
                all.filter(|(m, ..)| m.reason == Reason::Transfer && m.day <= end)
            {
                let one = Allocated {
                    item: None,
                    name: m.name.clone(),
                    look: m.look.clone(),
                    day: m.day,
                    when,
                    minor: m.minor.saturating_neg(),
                    about: m.about,
                    is_once,
                };
                // A move between two of these accounts takes nothing away.
                let other = found.iter().position(|(id, _, o)| {
                    *id != account.id
                        && o.minor == one.minor.saturating_neg()
                        && days_between(o.day, one.day).abs() <= 5
                });
                match other {
                    Some(place) => drop(found.remove(place)),
                    None => found.push((account.id, m.other, one)),
                }
            }
        }
        found.into_iter().map(|(_, to, one)| (to, one)).collect()
    }

    /// The goals that are open or that got something, each with its own transfers.
    fn funds(
        &self,
        start: Date,
        end: Date,
        is_now: bool,
        mut moves: Vec<(i64, Allocated)>,
    ) -> Vec<Fund> {
        moves.sort_by_key(|(_, a)| a.day);
        let days = i128::from(days_between(start, end) + 1);
        let all = self.goals.iter().map(|goal| {
            let mine = moves.iter().filter(|(id, _)| *id == goal.id);
            let entered = self.entries.iter().filter(|(id, day, _)| {
                *id == goal.id && (start..=end.min(self.today)).contains(day)
            });
            let gets = |account: &Account| {
                let to = goal.account.as_ref().map(|(id, _)| *id);
                let mut moves = account.moves.iter();
                moves.any(|m| m.reason == Reason::Transfer && m.minor < 0 && m.other == to)
            };
            let is_covered = goal.account.is_some() && self.counted.iter().any(gets);
            let share = goal.needed(self.today).filter(|_| is_now && !is_covered);
            let share = share.map_or(0, |a_month| {
                let share = i128::from(a_month) * days / i128::from(MONTH_DAYS);
                i64::try_from(share).unwrap_or(i64::MAX)
            });
            let mut plans = self.goal_plans.iter().rev();
            let chosen = plans.find(|(day, id, _)| *id == goal.id && *day <= start);
            Fund {
                goal: goal.clone(),
                moves: mine.map(|(_, a)| a.clone()).collect(),
                entered: entered.fold(0, |sum, (.., minor)| sum.saturating_add(*minor)),
                is_covered,
                usual: share.min(goal.remaining()),
                chosen: chosen.and_then(|(.., minor)| *minor),
            }
        });
        let all = all.map(|mut fund| {
            // Nobody saves more than there is to go.
            let most = fund.goal.remaining().saturating_add(fund.moved().max(0));
            fund.chosen = fund
                .chosen
                .map(|minor| if is_now { minor.min(most) } else { minor });
            fund
        });
        all.filter(|f| {
            let is_open = is_now && f.goal.remaining() > 0;
            is_open || f.cost() != 0 || !f.moves.is_empty()
        })
        .collect()
    }
}

impl Row {
    /// Whether it goes to or comes from savings that Straightline can't see. A person who
    /// gave incoming money a category knows better.
    fn is_saving(&self) -> bool {
        (!self.comes_in || self.category.is_none()) && sounds_like_saving(&self.payee)
    }
}

/// "Transfer to savings", but not "Save Mart".
pub fn sounds_like_saving(payee: &str) -> bool {
    let text = payee.to_lowercase();
    let mut words = text.split(|c: char| !c.is_alphanumeric());
    let moves = ["transfer", "xfer", "trnsfr"]
        .iter()
        .any(|w| text.contains(w));
    moves && words.any(|w| matches!(w, "sav" | "saving" | "savings" | "saver"))
}

/// Saves how much people want to save in all, for a period. Like all that people choose, it
/// holds for later periods until they choose again.
pub async fn choose_saving(
    db: &SqlitePool,
    start: Date,
    currency: Currency,
    saving: Option<i64>,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO plans (start_day, currency, saving) VALUES (?, ?, ?)
         ON CONFLICT (start_day) DO UPDATE SET currency = excluded.currency,
             saving = excluded.saving",
    )
    .bind(start.to_string())
    .bind(currency.code())
    .bind(saving)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn choose_card(
    db: &SqlitePool,
    start: Date,
    card: i64,
    plan: CardPlan,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO card_plans (account_id, start_day, extra, minimum, due_day, rate)
         VALUES (?, ?, ?, ?, ?, ?)
         ON CONFLICT (account_id, start_day) DO UPDATE SET extra = excluded.extra,
             minimum = excluded.minimum, due_day = excluded.due_day, rate = excluded.rate",
    )
    .bind(card)
    .bind(start.to_string())
    .bind(plan.extra)
    .bind(plan.minimum)
    .bind(plan.due_day)
    .bind(plan.rate)
    .execute(db)
    .await?;
    Ok(())
}

/// Saves how much people want to save for a goal. Nothing means what it takes to reach it in
/// time. The amount for all savings is from before there were goals, so it ends.
pub async fn choose_goal(
    db: &SqlitePool,
    start: Date,
    goal: i64,
    amount: Option<i64>,
) -> sqlx::Result<()> {
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query(
        "INSERT INTO goal_plans (goal_id, start_day, amount) VALUES (?, ?, ?)
         ON CONFLICT (goal_id, start_day) DO UPDATE SET amount = excluded.amount",
    )
    .bind(goal)
    .bind(start.to_string())
    .bind(amount)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO plans (start_day, currency, saving) SELECT ?, currency, NULL FROM goals
         WHERE id = ? ON CONFLICT (start_day) DO UPDATE SET saving = NULL",
    )
    .bind(start.to_string())
    .bind(goal)
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

async fn chosen_savings(db: &SqlitePool, currency: Currency) -> Result<Vec<(Date, Option<i64>)>> {
    let rows: Vec<(String, Option<i64>)> =
        sqlx::query_as("SELECT start_day, saving FROM plans WHERE currency = ? ORDER BY start_day")
            .bind(currency.code())
            .fetch_all(db)
            .await?;
    let read = |(day, saving): (String, _)| Ok((day.parse()?, saving));
    rows.into_iter().map(read).collect()
}

async fn card_plans(db: &SqlitePool) -> Result<Vec<(Date, i64, CardPlan)>> {
    type Found = (String, i64, i64, Option<i64>, Option<i8>, Option<i64>);
    let rows: Vec<Found> = sqlx::query_as(
        "SELECT start_day, account_id, extra, minimum, due_day, rate FROM card_plans
         ORDER BY start_day",
    )
    .fetch_all(db)
    .await?;
    let read = |(day, card, extra, minimum, due_day, rate): Found| {
        let plan = CardPlan {
            extra,
            minimum,
            due_day,
            rate,
        };
        Ok((day.parse()?, card, plan))
    };
    rows.into_iter().map(read).collect()
}

async fn goal_plans(db: &SqlitePool) -> Result<Vec<(Date, i64, Option<i64>)>> {
    let rows: Vec<(String, i64, Option<i64>)> =
        sqlx::query_as("SELECT start_day, goal_id, amount FROM goal_plans ORDER BY start_day")
            .fetch_all(db)
            .await?;
    let read = |(day, goal, amount): (String, _, _)| Ok((day.parse()?, goal, amount));
    rows.into_iter().map(read).collect()
}

/// What people wrote down for the goals without an account. What was there on the first day
/// was saved before.
async fn entries(db: &SqlitePool, goals: &[Goal]) -> Result<Vec<(i64, Date, i64)>> {
    let mut found = Vec::new();
    for goal in goals.iter().filter(|g| g.account.is_none()) {
        let mine = goals::entries(db, goal.id).await?;
        let first = mine.iter().map(|e| e.day).min();
        let later = mine.iter().filter(|e| Some(e.day) > first);
        found.extend(later.map(|e| (goal.id, e.day, e.amount)));
    }
    Ok(found)
}

/// What was bought with cards and paid to them. Anything that isn't a purchase or a refund
/// with a category is a payment.
async fn card_rows(db: &SqlitePool, currency: Currency) -> Result<Vec<CardRow>> {
    let mut query = QueryBuilder::<Sqlite>::new("SELECT t.day, t.account_id, COALESCE(");
    query.push(FLOW).push(
        " = 'out', 0) AS bought, SUM(t.amount)
         FROM transactions t JOIN accounts a ON a.id = t.account_id
         LEFT JOIN categories c ON c.id = t.category_id
         WHERE a.tracked = 1 AND a.kind = 'credit_card' AND t.gone_at IS NULL
             AND t.currency = ",
    );
    query
        .push_bind(currency.code().to_owned())
        .push(" GROUP BY t.day, t.account_id, bought ORDER BY t.day");
    let found: Vec<(String, i64, bool, i64)> = query.build_query_as().fetch_all(db).await?;
    let read = |(day, account, is_bought, minor): (String, i64, bool, i64)| {
        Ok(CardRow {
            day: day.parse()?,
            account,
            bought: if is_bought { minor.saturating_neg() } else { 0 },
            paid: if is_bought { 0 } else { minor },
        })
    };
    found.into_iter().map(read).collect()
}

/// What was borrowed from credit lines, without what the bank adds.
async fn borrowed(db: &SqlitePool, currency: Currency) -> Result<Vec<(i64, Date, i64)>> {
    let found: Vec<(i64, String, i64)> = sqlx::query_as(
        "SELECT t.account_id, t.day, -t.amount FROM transactions t
         JOIN accounts a ON a.id = t.account_id
         WHERE a.tracked = 1 AND a.is_credit_line = 1 AND t.gone_at IS NULL AND t.amount < 0
             AND t.currency = ? AND lower(t.description) NOT LIKE '%interest%'
             AND lower(t.description) NOT LIKE '%finance charge%'
             AND lower(t.description) NOT LIKE '% fee%'",
    )
    .bind(currency.code())
    .fetch_all(db)
    .await?;
    let read = |(loan, day, minor): (i64, String, i64)| Ok((loan, day.parse()?, minor));
    found.into_iter().map(read).collect()
}

async fn rows(db: &SqlitePool, currency: Currency) -> Result<Vec<Row>> {
    let mut query = QueryBuilder::<Sqlite>::new("SELECT t.day, t.account_id, ");
    query.push(FLOW).push(
        " AS flow, t.category_id, t.recurring_id, COALESCE(t.loan_id, r.loan_id),
             t.description, t.amount
         FROM transactions t JOIN accounts a ON a.id = t.account_id
         LEFT JOIN categories c ON c.id = t.category_id
         LEFT JOIN recurring r ON r.id = t.recurring_id
         WHERE a.tracked = 1 AND t.gone_at IS NULL AND flow IS NOT NULL AND t.currency = ",
    );
    query
        .push_bind(currency.code().to_owned())
        .push(" ORDER BY t.day, t.id");
    type Found = (
        String,
        i64,
        String,
        Option<i64>,
        Option<i64>,
        Option<i64>,
        String,
        i64,
    );
    let found: Vec<Found> = query.build_query_as().fetch_all(db).await?;
    let read = |(day, account, flow, category, item, loan, payee, minor): Found| {
        Ok(Row {
            day: day.parse()?,
            account,
            comes_in: flow == "in",
            category,
            item,
            loan,
            payee,
            minor,
        })
    };
    found.into_iter().map(read).collect()
}

/// The days that the main pay came, and when it comes next with how much. With more than one
/// regular income, the one that brings the most decides.
fn paydays(counted: &[Account], today: Date) -> (Vec<Date>, Vec<(Date, i64, bool)>) {
    let pay = |m: &&Move| m.reason == Reason::Income;
    let past = || counted.iter().flat_map(|a| &a.past).filter(pay);
    let coming = || counted.iter().flat_map(|a| &a.moves).filter(pay);
    let last = today.saturating_add(FARTHEST_PAYDAY.days());
    let next_of = |name: &str| {
        let mine = coming().filter(|m| m.name.eq_ignore_ascii_case(name) && m.day <= last);
        let mut mine: Vec<_> = mine.map(|m| (m.day, m.minor, m.about)).collect();
        mine.sort_by_key(|m| m.0);
        mine
    };
    let brings = |name: &str| {
        let since = today.saturating_sub(PAY_DAYS.days());
        let mine = past().filter(|m| m.day >= since && m.name.eq_ignore_ascii_case(name));
        mine.fold(0_i64, |sum, m| sum.saturating_add(m.minor))
    };
    let names = coming().map(|m| m.name.as_str());
    let main = names
        .filter(|name| !next_of(name).is_empty())
        .max_by_key(|name| brings(name));
    let Some(main) = main else {
        return (Vec::new(), Vec::new());
    };
    let mine = past().filter(|m| m.day <= today && m.name.eq_ignore_ascii_case(main));
    let mut days: Vec<Date> = mine.map(|m| m.day).collect();
    days.sort();
    days.dedup();
    (days, next_of(main))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn savings_are_known_by_name() {
        for yes in ["TRANSFER TO SAVINGS", "Online Xfer to SAV 0042"] {
            assert!(sounds_like_saving(yes), "{yes}");
        }
        for no in [
            "SAVE MART",
            "SAVINGS WAREHOUSE",
            "WIRE TRANSFER FEE",
            "Savannah Transfer",
        ] {
            assert!(!sounds_like_saving(no), "{no}");
        }
    }
}
