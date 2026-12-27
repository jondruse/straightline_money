//! The plan until the next payday, and earlier ones.

use askama::Template;
use axum::{
    Extension, Form,
    extract::{Path, Query, State},
    http::HeaderMap,
    response::{IntoResponse, Redirect, Response},
};
use jiff::civil::Date;
use serde::Deserialize;

use super::{
    App, AppState, Csrf, Result, Token,
    pages::{self, Shell, today},
    render, render_with_problems, typed_amount,
};
use crate::{
    accounts::{self, Kind, NewAccount},
    cycles::days_between,
    loans,
    money::{Currency, Money},
    plan::{self, Allocated, Card, CardPlan, Days, Fund, Loan, Pace, Payoff, Period, Plan, When},
    recurring::{self, Item},
    sync, ui,
};

const PAGE: &str = "/plan";
const AMOUNT: &str = "Enter an amount, such as 200.";
/// What the plus and minus buttons change, in whole dollars, euros and so on.
const STEP: i64 = 25;
/// How many payments to show before the rest is only a sum.
const INCOME_ROWS: usize = 3;

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Asked {
    /// The first day of a period.
    from: String,
    /// The card whose details are open.
    edit: String,
}

/// An amount with its buttons, as it was sent.
#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Amount {
    amount: String,
    /// Which button it was: "less", "more", or neither.
    step: String,
}

impl Amount {
    /// The new amount. Nothing if the field is empty.
    fn read(&self, currency: Currency, most: i64) -> std::result::Result<Option<i64>, ()> {
        let typed = match self.amount.trim() {
            "" => None,
            text => Some(typed_amount(text, currency).ok_or(())?.minor),
        };
        let step = STEP * 10_i64.pow(currency.decimals());
        let before = typed.unwrap_or(0);
        Ok(match self.step.as_str() {
            "less" => Some((before - step).max(0)),
            // A person can type more than there is, but the button stops there.
            "more" => Some((before + step).min(most.max(before))),
            _ => typed,
        })
    }
}

/// The details of a card, as they were typed.
#[derive(Clone, Deserialize, Default)]
#[serde(default)]
pub struct Details {
    minimum: String,
    due_day: String,
    rate: String,
    /// For a loan: the recurring payment that pays it.
    payment: String,
    /// For a mortgage or a HELOC: the house, or "new", and what it's worth.
    property: String,
    value: String,
}

#[derive(Clone, Copy, Default)]
struct Problems {
    minimum: Option<&'static str>,
    due_day: Option<&'static str>,
    rate: Option<&'static str>,
    value: Option<&'static str>,
}

impl Details {
    fn of(plan: &CardPlan, currency: Currency) -> Self {
        let minimum = plan.minimum.map(|m| ui::plain(Money::new(m, currency)));
        Self {
            minimum: minimum.unwrap_or_default(),
            due_day: plan.due_day.map(|d| d.to_string()).unwrap_or_default(),
            rate: plan.rate.map(rate_words).unwrap_or_default(),
            ..Self::default()
        }
    }

    fn of_loan(loan: &Loan, currency: Currency) -> Self {
        let home = loan.property.as_ref();
        let value = home.and_then(|p| p.value).map(|v| Money::new(v, currency));
        let id = |id: i64| id.to_string();
        Self {
            payment: loan
                .regular
                .as_ref()
                .map(|r| id(r.item))
                .unwrap_or_default(),
            property: home.map(|p| id(p.id)).unwrap_or_default(),
            value: value.map(ui::plain).unwrap_or_default(),
            ..Self::of(&loan.plan, currency)
        }
    }

    fn read(&self, extra: i64, currency: Currency) -> std::result::Result<CardPlan, Problems> {
        /// Nothing in an empty field, or what is wrong with it.
        fn read<T>(
            text: &str,
            words: &'static str,
            parse: impl Fn(&str) -> Option<T>,
        ) -> (Option<T>, Option<&'static str>) {
            match text.trim() {
                "" => (None, None),
                text => match parse(text) {
                    Some(value) => (Some(value), None),
                    None => (None, Some(words)),
                },
            }
        }
        let (minimum, no_minimum) = read(&self.minimum, "Enter an amount, such as 40.", |text| {
            typed_amount(text, currency).map(|m| m.minor)
        });
        let (due_day, no_due_day) = read(&self.due_day, "Enter a day from 1 to 31.", |text| {
            text.parse().ok().filter(|day| (1..=31).contains(day))
        });
        let (rate, no_rate) = read(&self.rate, "Enter a rate, such as 24.99.", |text| {
            // Two decimals, like dollars.
            let text = text.trim_end_matches('%').trim();
            let rate = Money::parse(text, Currency::USD).ok()?.minor;
            (0..=9_999).contains(&rate).then_some(rate)
        });
        let problems = Problems {
            minimum: no_minimum,
            due_day: no_due_day,
            rate: no_rate,
            value: None,
        };
        if no_minimum.or(no_due_day).or(no_rate).is_some() {
            return Err(problems);
        }
        Ok(CardPlan {
            extra,
            minimum,
            due_day,
            rate,
        })
    }
}

/// "24.99"
fn rate_words(rate: i64) -> String {
    format!("{}.{:02}", rate / 100, rate % 100)
}

/// "Dec 23", with the year if it's most of a year away.
fn near(day: Date, today: Date) -> String {
    let is_far = days_between(today, day).abs() > 300;
    day.strftime(if is_far { "%b %-d, %Y" } else { "%b %-d" })
        .to_string()
}

/// "Dec 1 – 14" or "Dec 23 – Jan 5", with the year if it's most of a year ago.
pub fn span((start, end): Days, today: Date) -> String {
    let is_one_month = start.first_of_month() == end.first_of_month();
    let last = end.strftime(if is_one_month { "%-d" } else { "%b %-d" });
    let year = if days_between(end, today) > 300 {
        end.strftime(", %Y").to_string()
    } else {
        String::new()
    };
    format!("{} – {last}{year}", start.strftime("%b %-d"))
}

/// A button to another period.
struct Neighbor {
    start: Date,
    label: &'static str,
    days: String,
}

/// An amount that people can change.
struct Stepper {
    /// Of the field, and of the thing it belongs to.
    id: String,
    action: String,
    label: &'static str,
    text: String,
    /// The most that the plus button goes to.
    most: String,
    has_dollars: bool,
    code: Currency,
    problem: Option<&'static str>,
}

impl Stepper {
    fn new(id: String, label: &'static str, now: &Period, minor: i64, most: i64) -> Self {
        let plain = |minor: i64| {
            let text = ui::plain(now.money(minor));
            let zeros = format!(".{}", "0".repeat(now.currency.decimals() as usize));
            text.strip_suffix(&zeros).map(str::to_owned).unwrap_or(text)
        };
        Self {
            action: format!("{PAGE}/{}", id.replace('-', "/")),
            id,
            label,
            text: plain(minor),
            most: plain(most.max(0)),
            has_dollars: now.currency == Currency::USD,
            code: now.currency,
            problem: None,
        }
    }

    /// Puts back what a person typed, with what is wrong with it.
    fn or_typed(mut self, typed: Option<&Typed>) -> Self {
        if let Some(Typed::Amount { id, text }) = typed
            && *id == self.id
        {
            self.text = text.clone();
            self.problem = Some(AMOUNT);
        }
        self
    }
}

/// What couldn't be read.
enum Typed {
    Amount { id: String, text: String },
    Details(i64, Details, Problems),
}

struct CardView {
    id: i64,
    name: String,
    balance: Option<Money>,
    /// How the balance changed, and whether that's good.
    trend: Option<(String, bool)>,
    rate: Option<String>,
    bought: Money,
    minimum: Option<Money>,
    minimum_words: String,
    counts_minimum: bool,
    /// Nothing if there is no older balance to pay down.
    extra: Option<Stepper>,
    planned_extra: Money,
    pace: Option<String>,
    send: Money,
    send_label: String,
    send_notes: Vec<String>,
    /// Its details, if they are open.
    details: Option<(Details, Problems)>,
}

impl CardView {
    fn new(card: &Card, now: &Period, today: Date, edit: &str, typed: Option<&Typed>) -> Self {
        let day = |day: Date| near(day, today);
        let counts_minimum = card.minimum() > 0;
        let minimum_words = match (card.plan.minimum, card.due) {
            (None, _) => "Not held back until you add it".into(),
            _ if !card.has_older() => "Nothing owed from before".into(),
            (_, None) => "Not held back until you add its due day".into(),
            (_, Some(due)) if card.is_due_now => format!("Due {}", day(due)),
            (_, Some(due)) => format!("Due {}, so it waits for the next plan", day(due)),
        };
        let pace = match card.payoff(now.start, now.every()) {
            _ if !card.has_older() => None,
            Some(Payoff::Now) => Some("Clears the older balance".into()),
            Some(Payoff::Around(done)) => Some(format!("Paid off around {}", day(done))),
            Some(Payoff::Far) => Some("Over 3 years to pay off".into()),
            None if card.plan.rate.is_none() => Some("Add the rate for a payoff date".into()),
            None => Some("On top of the minimum".into()),
        };
        let owes_minimum = counts_minimum && card.paid < card.minimum();
        let due = card.due.filter(|_| owes_minimum);
        let before = if now.by_pay {
            "payday"
        } else {
            "the month ends"
        };
        let send_label = match due {
            _ if card.to_send() == 0 && card.paid > 0 => "Nothing more to send".into(),
            _ if card.to_send() == 0 => "Nothing to send yet".into(),
            Some(due) if due < today => "Send now".into(),
            Some(due) => format!("Send by {}", day(due)),
            None => format!("Send before {before}"),
        };
        let mut send_notes = Vec::new();
        if let Some(due) = due.filter(|due| *due < today) {
            send_notes.push(format!("The minimum was due {}.", day(due)));
        }
        if card.to_send() > 0 && card.paid > 0 {
            let paid = now.money(card.paid);
            send_notes.push(format!("Without the {paid} that you already paid"));
        } else if card.to_send() > 0 && card.bought > 0 {
            send_notes.push("Includes new spending".into());
        }
        if card.paid_ahead() > 0 {
            send_notes.push(format!(
                "You already paid {} more than the plan. If that came out of this income, add it to the additional payment.",
                now.money(card.paid_ahead())
            ));
        }
        let details = match typed {
            Some(Typed::Details(id, fields, problems)) if *id == card.id => {
                Some((fields.clone(), *problems))
            }
            _ => (edit == card.id.to_string())
                .then(|| (Details::of(&card.plan, now.currency), Problems::default())),
        };
        let most = card.extra().saturating_add(now.left().max(0));
        let extra = Stepper::new(
            format!("card-{}", card.id),
            "Additional payment",
            now,
            card.extra(),
            most.min(card.most_extra()),
        );
        Self {
            id: card.id,
            name: card.name.clone(),
            balance: card.owed.map(|minor| now.money(minor)),
            trend: card.trend.map(|trend| trend_words(trend, now, today)),
            rate: card.plan.rate.map(rate_words),
            bought: now.money(card.bought),
            minimum: card.plan.minimum.map(|minor| now.money(minor)),
            minimum_words,
            counts_minimum,
            extra: card.has_older().then(|| extra.or_typed(typed)),
            planned_extra: now.money(card.extra()),
            pace,
            send: now.money(card.to_send()),
            send_label,
            send_notes,
            details,
        }
    }
}

struct LoanView {
    id: i64,
    name: String,
    is_line: bool,
    is_mortgage: bool,
    balance: Option<Money>,
    trend: Option<(String, bool)>,
    rate: Option<String>,
    borrowed: Money,
    /// Only for a loan that can be for a house.
    home: Option<HomeView>,
    can_have_home: bool,
    /// The regular payment and its ID, or what people typed.
    item: Option<i64>,
    payment: Option<String>,
    payment_words: String,
    is_counted: bool,
    extra: Option<Stepper>,
    planned_extra: Money,
    pace: String,
    send: Money,
    send_label: String,
    send_notes: Vec<String>,
    details: Option<(Details, Problems)>,
}

impl LoanView {
    fn icon(&self) -> &'static str {
        if self.is_mortgage { "housing" } else { "bank" }
    }
}

struct HomeView {
    id: i64,
    value: Option<Money>,
    /// What is left of it after all its loans, and whether there is another one.
    owned: Option<Money>,
    shared: bool,
}

/// How a balance changed, and whether that's good.
fn trend_words((day, more): (Date, i64), now: &Period, today: Date) -> (String, bool) {
    let size = ui::whole(now.money(more.saturating_abs()));
    let since = near(day, today);
    let words = match more {
        0 => format!("Same as {since}"),
        ..0 => format!("Down {size} since {since}"),
        _ => format!("Up {size} since {since}"),
    };
    (words, more <= 0)
}

impl LoanView {
    fn new(loan: &Loan, now: &Period, today: Date, edit: &str, typed: Option<&Typed>) -> Self {
        let day = |day: Date| near(day, today);
        let typed_minimum = loan.plan.minimum.filter(|_| loan.regular.is_none());
        let paid = loan.payments.iter().rfind(|a| a.is_paid());
        let open = loan.payments.iter().find(|a| !a.is_paid());
        let payment = match (&loan.regular, typed_minimum) {
            // What this plan pays, if it pays any.
            _ if !loan.payments.is_empty() => {
                let about = if loan.payments.iter().any(|a| a.about) {
                    "~"
                } else {
                    ""
                };
                Some(format!("{about}{}", now.money(loan.regular_cost())))
            }
            (Some(regular), _) => {
                let about = if regular.about { "~" } else { "" };
                Some(format!("{about}{}", now.money(regular.cents)))
            }
            (None, minimum) => minimum.map(|minor| now.money(minor).to_string()),
        };
        let payment_words = match (open, paid, &loan.regular) {
            (Some(open), ..) if open.when == When::Late => format!("Expected {}", day(open.day)),
            (Some(open), ..) => format!("Due {}", day(open.day)),
            (_, Some(paid), _) => format!("Paid {}", day(paid.day)),
            (.., Some(regular)) => match regular.next {
                Some(next) => format!("Due {}, so it waits for the next plan", day(next)),
                None => "It didn’t come when it was due".into(),
            },
            _ => match (typed_minimum, loan.due) {
                (None, _) => "Not in the plan until you choose it".into(),
                (_, None) => "Not in the plan until you add its due day".into(),
                (_, Some(due)) if loan.is_due_now => format!("Due {}", day(due)),
                (_, Some(due)) => format!("Due {}, so it waits for the next plan", day(due)),
            },
        };
        let pace = match loan.payoff(today, now.every()) {
            Some(Payoff::Far) => "Over 40 years to pay off".into(),
            Some(Payoff::Around(done)) => {
                format!("Paid off around {}", done.strftime("%B %Y"))
            }
            _ if loan.plan.rate.is_none() => "Add the rate for a payoff date".into(),
            _ => "On top of the regular payment".into(),
        };
        let send_label = match loan.next_due() {
            _ if loan.to_send() == 0 && loan.paid() > 0 => "Nothing more to pay".into(),
            _ if loan.to_send() == 0 => "Nothing to pay in this plan".into(),
            Some(due) if due < today => "Pay now".into(),
            Some(due) => format!("Pay by {}", day(due)),
            None if now.by_pay => "Pay before payday".into(),
            None => "Pay before the month ends".into(),
        };
        let mut send_notes = Vec::new();
        if loan.paid() > 0 {
            send_notes.push(format!("You already paid {}", now.money(loan.paid())));
        }
        if loan.drawn > 0 {
            send_notes.push(format!(
                "You moved {} from it to your accounts, so the plan has that much more.",
                now.money(loan.drawn)
            ));
        }
        let details = match typed {
            Some(Typed::Details(id, fields, problems)) if *id == loan.id => {
                Some((fields.clone(), *problems))
            }
            _ => (edit == loan.id.to_string()).then(|| {
                let fields = Details::of_loan(loan, now.currency);
                (fields, Problems::default())
            }),
        };
        let most = loan.extra().saturating_add(now.left().max(0));
        let extra = Stepper::new(
            format!("card-{}", loan.id),
            "Additional payment",
            now,
            loan.extra(),
            most.min(loan.most_extra()),
        );
        Self {
            id: loan.id,
            name: loan.name.clone(),
            is_line: loan.kind == Kind::CreditLine,
            is_mortgage: loan.kind == Kind::Mortgage,
            balance: loan.owed.map(|minor| now.money(minor)),
            trend: loan.trend.map(|trend| trend_words(trend, now, today)),
            rate: loan.plan.rate.map(rate_words),
            borrowed: now.money(loan.borrowed),
            home: loan.property.as_ref().map(|p| HomeView {
                id: p.id,
                value: p.value.map(|minor| now.money(minor)),
                owned: p.owned().map(|minor| now.money(minor)),
                shared: p.owed != loan.owed,
            }),
            can_have_home: loan.kind.has_property(),
            item: loan.regular.as_ref().map(|r| r.item),
            payment,
            payment_words,
            is_counted: !loan.payments.is_empty() || loan.minimum() > 0,
            extra: (loan.most_extra() > 0).then(|| extra.or_typed(typed)),
            planned_extra: now.money(loan.extra()),
            pace,
            send: now.money(loan.to_send()),
            send_label,
            send_notes,
            details,
        }
    }
}

struct FundView {
    id: i64,
    name: String,
    /// "$1,900 of $5,600 by Jun 30"
    progress: String,
    percent: i64,
    moves: Vec<Allocated>,
    /// Nothing if regular transfers fill it.
    amount: Option<Stepper>,
    planned: Money,
    pace: String,
    is_good: bool,
    is_bad: bool,
}

impl FundView {
    fn new(fund: &Fund, now: &Period, today: Date, typed: Option<&Typed>) -> Self {
        let goal = &fund.goal;
        let whole = |minor: i64| ui::whole(goal.money(minor));
        let day = |day: Date| near(day, today);
        let by = goal.by_day.map(|by| format!(" by {}", day(by)));
        let pace = fund.pace(now.start, now.every());
        let each = if now.by_pay { "payday" } else { "month" };
        let words = match pace {
            Pace::Reached => "You did it".into(),
            Pace::Nothing if fund.is_covered => "Its transfer isn’t due in this plan".into(),
            Pace::Nothing => "Nothing planned for this goal".into(),
            Pace::Full(Some(full)) => format!("Full around {} at this pace", day(full)),
            Pace::Full(None) => "Over 50 years at this pace".into(),
            Pace::OnTrack(full) => format!("On track, full around {}", day(full)),
            Pace::Behind(minor, by) => {
                // Whole amounts are easier to plan with, and rounding up still gets there.
                let unit = 10_i64.pow(now.currency.decimals());
                let needed = (minor.saturating_add(unit - 1) / unit).saturating_mul(unit);
                format!(
                    "Behind. {} each {each} gets there by {}",
                    whole(needed),
                    day(by)
                )
            }
            Pace::Late => "Its date has passed".into(),
        };
        let most = fund.planned().saturating_add(now.left().max(0));
        let to_go = goal.remaining().saturating_add(fund.moved().max(0));
        let amount = Stepper::new(
            format!("goal-{}", goal.id),
            "This paycheck",
            now,
            fund.planned(),
            most.min(to_go),
        );
        Self {
            id: goal.id,
            name: goal.name.clone(),
            progress: format!(
                "{} of {}{}",
                whole(goal.saved),
                whole(goal.target),
                by.unwrap_or_default()
            ),
            percent: goal.percent(),
            moves: fund.moves.clone(),
            amount: (!fund.is_covered).then(|| amount.or_typed(typed)),
            planned: now.money(fund.cost()),
            pace: words,
            is_good: matches!(pace, Pace::Reached | Pace::OnTrack(_)),
            is_bad: matches!(pace, Pace::Behind(..) | Pace::Late),
        }
    }
}

#[derive(Template)]
#[template(path = "plan.html")]
struct Page {
    shell: Shell,
    needs_someone: bool,
    today: Date,
    now: Period,
    before: Option<Neighbor>,
    after: Option<Neighbor>,
    old: Option<Date>,
    cards: Vec<CardView>,
    loans: Vec<LoanView>,
    /// What a loan's details can choose from, if they are open.
    choices: Choices,
    funds: Vec<FundView>,
    /// What to save in all, if there are no goals.
    saving: Option<Stepper>,
}

impl Page {
    fn is_now(&self) -> bool {
        self.after.is_none()
    }

    /// "Dec 23 – Jan 5"
    fn days(&self) -> String {
        span((self.now.start, self.now.end), self.today)
    }

    /// The days with something to pay. For an earlier plan, the days when it was paid.
    fn bill_days(&self) -> Vec<(String, Vec<&Allocated>)> {
        let mut days: Vec<(String, Vec<&Allocated>)> = Vec::new();
        for bill in &self.now.allocated {
            if self.is_now() && bill.is_paid() {
                continue;
            }
            let label = match bill.when {
                When::Late => format!("Expected {}", bill.day.strftime("%b %-d")),
                _ if bill.day == self.today => "Today".into(),
                _ => bill.day.strftime("%a, %b %-d").to_string(),
            };
            match days.last_mut() {
                Some((last, bills)) if *last == label => bills.push(bill),
                _ => days.push((label, vec![bill])),
            }
        }
        days
    }

    /// The newest payments, and how much the others add up to.
    fn income(&self) -> (Vec<(Date, String, i64)>, usize, i64) {
        let mut all = self.now.income.clone();
        all.sort_by_key(|(day, ..)| std::cmp::Reverse(*day));
        let rest = all.split_off(all.len().min(INCOME_ROWS));
        let sum = rest.iter().map(|(.., minor)| *minor);
        (all, rest.len(), sum.fold(0, i64::saturating_add))
    }

    /// "Everyday Checking", or "3 accounts"
    fn account_words(&self) -> String {
        match self.now.accounts.as_slice() {
            [(_, name)] => name.clone(),
            all => ui::counted(all.len(), "account"),
        }
    }

    /// What was in the accounts before, if it's still there.
    fn kept(&self) -> Option<Money> {
        let before = self.now.held_before.filter(|minor| *minor > 0)?;
        (self.now.held? >= before).then(|| self.now.money(before))
    }

    /// "in 10 days"
    fn next_pay_words(&self, day: &Date) -> String {
        match days_between(self.today, *day) {
            ..0 => "expected by now".into(),
            0 => "today".into(),
            1 => "tomorrow".into(),
            days => format!("in {days} days"),
        }
    }
}

#[derive(Default)]
struct Choices {
    /// Recurring payments that go to no other loan, with their price.
    payments: Vec<(i64, String)>,
    properties: Vec<(i64, String)>,
}

impl Choices {
    async fn load(app: &App, loan: i64, currency: Currency) -> anyhow::Result<Self> {
        let items = recurring::load(&app.db).await?;
        let is_free = |i: &&Item| {
            let other = i.loan.as_ref().filter(|(id, _)| *id != loan);
            i.is_active() && i.currency == currency && other.is_none()
        };
        let mut items: Vec<&Item> = items.iter().filter(is_free).collect();
        // The payment of a loan is one of the largest.
        items.sort_by_key(|i| (i.loan.is_none(), -i.cents()));
        let words = |i: &Item| format!("{}, {} {}", i.name, i.price(), i.every.unit());
        let accounts = accounts::list(&app.db).await?;
        let homes = accounts
            .into_iter()
            .filter(|a| a.kind == Kind::Property && a.currency == currency);
        Ok(Self {
            payments: items.into_iter().map(|i| (i.id, words(i))).collect(),
            properties: homes.map(|a| (a.id, a.name)).collect(),
        })
    }
}

async fn show(
    app: &App,
    headers: &HeaderMap,
    csrf: String,
    asked: &Asked,
    typed: Option<Typed>,
) -> Result {
    let today = today();
    let plan = Plan::load(&app.db, today).await?;
    let (now, before, after) = plan.from(asked.from.parse().ok());
    let is_next_now = after.is_some_and(|(start, _)| start == plan.now().start);
    let neighbor = |days: Days, label| Neighbor {
        start: days.0,
        label,
        days: span(days, today),
    };
    let (previous, next) = match (now.by_pay, is_next_now) {
        (true, true) => ("Previous pay period", "Current pay period"),
        (true, false) => ("Previous pay period", "Next pay period"),
        (false, true) => ("Previous month", "This month"),
        (false, false) => ("Previous month", "Next month"),
    };
    let connections = sync::statuses(&app.db).await?;
    let typed_ref = typed.as_ref();
    let cards = now.cards.iter();
    let funds = now.funds.iter();
    let saving = now.saving().max(0);
    let most = saving.saturating_add(now.left().max(0));
    let open = match &typed {
        Some(Typed::Details(id, ..)) => Some(*id),
        _ => asked.edit.parse().ok(),
    };
    let choices = match open.filter(|id| now.loans.iter().any(|l| l.id == *id)) {
        Some(loan) => Choices::load(app, loan, now.currency).await?,
        None => Choices::default(),
    };
    let loans = now.loans.iter();
    let page = Page {
        shell: Shell::load(app, headers, csrf).await?,
        needs_someone: connections.iter().any(sync::Status::needs_someone),
        today,
        cards: cards
            .map(|c| CardView::new(c, &now, today, &asked.edit, typed_ref))
            .collect(),
        loans: loans
            .map(|l| LoanView::new(l, &now, today, &asked.edit, typed_ref))
            .collect(),
        choices,
        funds: funds
            .map(|f| FundView::new(f, &now, today, typed_ref))
            .collect(),
        saving: now.funds.is_empty().then(|| {
            Stepper::new("saving".into(), "This paycheck", &now, saving, most).or_typed(typed_ref)
        }),
        now,
        before: before.map(|days| neighbor(days, previous)),
        after: after.map(|days| neighbor(days, next)),
        old: plan.old(),
    };
    if typed.is_some() {
        render_with_problems(page)
    } else {
        render(page)
    }
}

pub async fn page(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Query(asked): Query<Asked>,
) -> Result {
    show(&app, &headers, csrf, &asked, None).await
}

/// Back to the part of the page that changed.
fn back_to(id: &str) -> Response {
    Redirect::to(&format!("{PAGE}#{id}")).into_response()
}

fn typed_amount_again(id: String, fields: Amount) -> Option<Typed> {
    Some(Typed::Amount {
        id,
        text: fields.amount,
    })
}

/// How much to save in all.
pub async fn choose_saving(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Form(fields): Form<Amount>,
) -> Result {
    let now = Plan::load(&app.db, today()).await?.now();
    let most = now.saving().saturating_add(now.left().max(0));
    let Ok(minor) = fields.read(now.currency, most) else {
        let typed = typed_amount_again("saving".into(), fields);
        return show(&app, &headers, csrf, &Asked::default(), typed).await;
    };
    // The usual amount stays the usual one, so it follows new transfers.
    let is_usual = now.chosen_saving.is_none() && minor == Some(now.saving().max(0));
    let minor = minor.filter(|_| !is_usual);
    plan::choose_saving(&app.db, now.start, now.currency, minor).await?;
    Ok(back_to("saving"))
}

/// How much to save for a goal.
pub async fn choose_goal(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Form(fields): Form<Amount>,
) -> Result {
    let now = Plan::load(&app.db, today()).await?.now();
    let Some(fund) = now.funds.iter().find(|f| f.goal.id == id) else {
        return Ok(pages::not_found().await);
    };
    let place = format!("goal-{id}");
    let most = fund.planned().saturating_add(now.left().max(0));
    let to_go = fund.goal.remaining().saturating_add(fund.moved().max(0));
    let Ok(minor) = fields.read(now.currency, most.min(to_go)) else {
        let typed = typed_amount_again(place, fields);
        return show(&app, &headers, csrf, &Asked::default(), typed).await;
    };
    let minor = minor.filter(|minor| !fund.is_usual(*minor));
    plan::choose_goal(&app.db, now.start, id, minor).await?;
    Ok(back_to(&place))
}

/// How much to pay on top of the minimum.
pub async fn choose_extra(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Form(fields): Form<Amount>,
) -> Result {
    let now = Plan::load(&app.db, today()).await?.now();
    let card = now.cards.iter().find(|c| c.id == id);
    let loan = now.loans.iter().find(|l| l.id == id);
    let found = card.map(|c| (c.extra(), c.most_extra(), c.plan));
    let found = found.or(loan.map(|l| (l.extra(), l.most_extra(), l.plan)));
    let Some((extra, most_extra, plan)) = found else {
        return Ok(pages::not_found().await);
    };
    let place = format!("card-{id}");
    let most = extra.saturating_add(now.left().max(0));
    let Ok(minor) = fields.read(now.currency, most.min(most_extra)) else {
        let typed = typed_amount_again(place, fields);
        return show(&app, &headers, csrf, &Asked::default(), typed).await;
    };
    let plan = CardPlan {
        extra: minor.unwrap_or(0),
        ..plan
    };
    plan::choose_card(&app.db, now.start, id, plan).await?;
    Ok(back_to(&place))
}

/// What the statement of a card or a loan says.
pub async fn save_details(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Form(fields): Form<Details>,
) -> Result {
    let now = Plan::load(&app.db, today()).await?.now();
    if let Some(loan) = now.loans.iter().find(|l| l.id == id) {
        return save_loan(&app, &headers, csrf, &now, loan, fields).await;
    }
    let Some(card) = now.cards.iter().find(|c| c.id == id) else {
        return Ok(pages::not_found().await);
    };
    match fields.read(card.plan.extra, now.currency) {
        Ok(plan) => {
            plan::choose_card(&app.db, now.start, id, plan).await?;
            Ok(back_to(&format!("card-{id}")))
        }
        Err(problems) => {
            let typed = Some(Typed::Details(id, fields, problems));
            show(&app, &headers, csrf, &Asked::default(), typed).await
        }
    }
}

/// The house in the form of a loan.
enum Home {
    Same,
    Is(Option<i64>),
    New,
}

async fn save_loan(
    app: &App,
    headers: &HeaderMap,
    csrf: String,
    now: &Period,
    loan: &Loan,
    fields: Details,
) -> Result {
    let choices = Choices::load(app, loan.id, now.currency).await?;
    let payment: Option<i64> = fields.payment.parse().ok();
    let old = loan.property.as_ref();
    let text = fields.value.trim();
    let value = typed_amount(text, now.currency).map(|m| m.minor);
    let id: Option<i64> = fields.property.parse().ok();
    let id = id.filter(|id| choices.properties.iter().any(|(known, _)| known == id));
    let is_changed = value.is_some() && value != old.and_then(|p| p.value);
    let mut no_value = None;
    if !text.is_empty() && value.is_none() {
        no_value = Some("Enter an amount, such as 390,000.");
    }
    let home = match fields.property.as_str() {
        _ if !loan.kind.has_property() => Home::Same,
        "new" if value.is_none() => {
            no_value = no_value.or(Some("Enter what it’s worth."));
            Home::Same
        }
        "new" => Home::New,
        _ if id.is_some() => Home::Is(id),
        // Without any property yet, there is only the field for its value.
        _ if value.is_some() && choices.properties.is_empty() => Home::New,
        _ if is_changed => {
            no_value = no_value.or(Some("Choose the property that is worth this."));
            Home::Same
        }
        _ => Home::Is(None),
    };
    let plan = match (fields.read(loan.plan.extra, now.currency), no_value) {
        (Ok(plan), None) => plan,
        (plan, value) => {
            let problems = Problems {
                value,
                ..plan.err().unwrap_or_default()
            };
            let typed = Some(Typed::Details(loan.id, fields, problems));
            return show(app, headers, csrf, &Asked::default(), typed).await;
        }
    };
    let before = loan.regular.as_ref().map(|r| r.item);
    if payment != before && !loans::choose_payment(&app.db, loan.id, payment).await? {
        return Ok(pages::stale_form());
    }
    plan::choose_card(&app.db, now.start, loan.id, plan).await?;
    let mut tx = app.db.begin_with("BEGIN IMMEDIATE").await?;
    let home = match home {
        Home::Same => None,
        Home::Is(id) => {
            loans::choose_property(&mut tx, loan.id, id).await?;
            id
        }
        Home::New => {
            let new = NewAccount {
                name: &format!("{} property", loan.name),
                institution: None,
                kind: Kind::Property,
                currency: now.currency,
                provider: None,
            };
            let id = accounts::add(&mut tx, &new).await?;
            loans::choose_property(&mut tx, loan.id, Some(id)).await?;
            Some(id)
        }
    };
    if let (Some(home), Some(value)) = (home, value.filter(|_| is_changed)) {
        accounts::set_balance(&mut tx, home, today(), now.money(value)).await?;
    }
    tx.commit().await?;
    Ok(back_to(&format!("card-{}-part", loan.id)))
}

/// Where this page was before.
pub async fn moved() -> Redirect {
    Redirect::permanent(PAGE)
}
