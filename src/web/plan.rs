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
    recurring::{self as recurring_page, Bar},
    render, render_with_problems,
    runway::Runway,
    typed_amount,
};
use crate::{
    accounts::{self, Kind, NewAccount},
    cycles::days_between,
    loans,
    money::{Currency, Money},
    plan::{
        self, Allocated, Card, CardPlan, Days, Fund, Loan, Pace, Payoff, Period, Plan, Property,
        When,
    },
    recurring::{self, Item, State as Status},
    sync, ui,
};

const PAGE: &str = "/plan";
const AMOUNT: &str = "Enter an amount, such as 200.";
/// What the plus and minus buttons change, in whole dollars, euros and so on.
const STEP: i64 = 25;

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Asked {
    /// The first day of a period.
    from: String,
    /// The card whose details are open.
    edit: String,
    /// The recurring payment whose details are open, with its day: "5-2027-01-02".
    bill: String,
    /// What an import just did, for a message at the top.
    added: Option<usize>,
    skipped: usize,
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
    rate: Option<String>,
    bought: Money,
    minimum: Option<Money>,
    minimum_label: String,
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
        let minimum_label = match (card.plan.minimum, card.due) {
            (None, _) => "Minimum".into(),
            _ if !card.has_older() => "Minimum, nothing owed from before".into(),
            (_, None) => "Minimum, not held back without its due day".into(),
            (_, Some(due)) if card.is_due_now => format!("Minimum, due {}", day(due)),
            (_, Some(due)) => format!("Next plan, due {}", day(due)),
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
            rate: card.plan.rate.map(rate_words),
            bought: now.money(card.bought),
            minimum: card.plan.minimum.map(|minor| now.money(minor)),
            minimum_label,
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
    look: &'static str,
    balance: Option<Money>,
    rate: Option<String>,
    borrowed: Money,
    has_borrowed: bool,
    can_have_home: bool,
    /// The regular payment and its ID, or what people typed.
    item: Option<i64>,
    payment: Option<String>,
    payment_label: String,
    is_counted: bool,
    extra: Option<Stepper>,
    planned_extra: Money,
    has_extra: bool,
    pace: String,
    send: Money,
    send_label: String,
    send_notes: Vec<String>,
    details: Option<(Details, Problems)>,
}

/// A house with all its loans.
struct HomeView {
    id: i64,
    name: String,
    value: Option<Money>,
    /// What is left of it after all its loans.
    owned: Option<Money>,
    owned_words: &'static str,
    /// Where each part of the bar starts, how wide it is, and the name of its color.
    bar: Vec<(f64, f64, &'static str)>,
    loans: Vec<LoanView>,
}

impl HomeView {
    fn new(home: &Property, now: &Period, loans: Vec<LoanView>) -> Self {
        let mine = |l: &&Loan| l.property.as_ref().is_some_and(|p| p.id == home.id);
        let owed: Vec<i64> = now
            .loans
            .iter()
            .filter(mine)
            .map(|l| l.owed.unwrap_or(0).max(0))
            .collect();
        let total = owed.iter().fold(0_i64, |s, minor| s.saturating_add(*minor));
        let whole = home.value.unwrap_or(0).max(total);
        let mut bar = Vec::new();
        let mut start = 0.0;
        let yours = home.owned().unwrap_or(0).max(0);
        let parts = owed.iter().enumerate();
        let parts = parts.map(|(n, minor)| (*minor, if n == 0 { "debt" } else { "debt2" }));
        for (minor, color) in parts.chain([(yours, "yours")]) {
            let width = minor as f64 * 100.0 / whole.max(1) as f64;
            if width > 0.0 {
                bar.push((start, width, color));
            }
            start += width;
        }
        Self {
            id: home.id,
            name: home.name.clone(),
            value: home.value.map(|minor| now.money(minor)),
            owned: home.owned().map(|minor| now.money(minor)),
            owned_words: match owed.len() {
                // A loan can be switched off, and still count here.
                _ if home.owed != Some(total) => "all its loans",
                1 => "the loan",
                2 => "both loans",
                _ => "all its loans",
            },
            bar: home.value.map(|_| bar).unwrap_or_default(),
            loans,
        }
    }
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
        let payment_label = match (open, paid, &loan.regular) {
            (Some(open), ..) if open.when == When::Late => {
                format!("Payment, expected {}", day(open.day))
            }
            (Some(open), ..) => format!("Payment, due {}", day(open.day)),
            (_, Some(paid), _) => format!("Payment, paid {}", day(paid.day)),
            (.., Some(regular)) => match regular.next {
                Some(next) => format!("Next plan, due {}", day(next)),
                None => "Payment didn’t come when it was due".into(),
            },
            _ => match (typed_minimum, loan.due) {
                (None, _) => "Payment".into(),
                (_, None) => "Payment, not in the plan without its due day".into(),
                (_, Some(due)) if loan.is_due_now => format!("Payment, due {}", day(due)),
                (_, Some(due)) => format!("Next plan, due {}", day(due)),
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
            look: accounts::look(loan.kind, &loan.name),
            balance: loan.owed.map(|minor| now.money(minor)),
            rate: loan.plan.rate.map(rate_words),
            borrowed: now.money(loan.borrowed),
            has_borrowed: loan.borrowed != 0,
            can_have_home: loan.kind.has_property(),
            item: loan.regular.as_ref().map(|r| r.item),
            payment,
            payment_label,
            is_counted: !loan.payments.is_empty() || loan.minimum() > 0,
            extra: (loan.most_extra() > 0).then(|| extra.or_typed(typed)),
            planned_extra: now.money(loan.extra()),
            has_extra: loan.extra() > 0,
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
    /// Only if a part of it was moved.
    to_move: Option<Money>,
    pace: String,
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
            to_move: Some(fund.planned().saturating_sub(fund.moved()))
                .filter(|minor| fund.moved() > 0 && !fund.is_covered && *minor > 0)
                .map(|minor| now.money(minor)),
            planned: now.money(fund.cost()),
            pace: words,
            is_bad: matches!(pace, Pace::Behind(..) | Pace::Late),
        }
    }
}

/// A recurring payment on one day, with its details.
struct Bill<'a> {
    it: Allocated,
    item: Option<&'a Item>,
    bars: Vec<Bar>,
    is_open: bool,
}

impl<'a> Bill<'a> {
    /// Bills by day. One that people just stopped counting stays, to count it again.
    fn all(now: &Period, items: &'a [Item], open: &str) -> Vec<Self> {
        let open = open.split_once('-');
        let open = open.and_then(|(id, day)| Some((id.parse::<i64>().ok()?, day.parse().ok()?)));
        let mut all = now.allocated.clone();
        let left_out = open.and_then(|(id, day)| {
            let item = items.iter().find(|i| i.id == id && !i.is_active())?;
            let is_here = all.iter().any(|a| a.item == Some(id) && a.day == day);
            (!is_here && (now.start..=now.end).contains(&day)).then_some((item, day))
        });
        if let Some((item, day)) = left_out {
            let paid = item.charges.iter().find(|c| c.day == day);
            let place = all.partition_point(|a| a.day <= day);
            let one = Allocated {
                item: Some(item.id),
                name: item.name.clone(),
                look: item.look().to_owned(),
                day,
                when: if paid.is_some() {
                    When::Paid
                } else {
                    When::Due
                },
                minor: paid.map_or(item.cents(), |c| c.cents),
                about: paid.is_none() && item.varies(),
                is_once: false,
            };
            all.insert(place, one);
        }
        let bill = |it: Allocated| {
            let item = items.iter().find(|i| Some(i.id) == it.item);
            Self {
                bars: item.map(recurring_page::bars).unwrap_or_default(),
                is_open: open.is_some_and(|(id, day)| it.item == Some(id) && it.day == day),
                item,
                it,
            }
        };
        all.into_iter().map(bill).collect()
    }

    fn is_counted(&self) -> bool {
        // A cancelled one can still have charges that count.
        self.item
            .as_ref()
            .is_none_or(|i| i.state != Status::Dismissed)
    }

    /// Where it is on the page, for its switches.
    fn place(&self, from: &Date) -> recurring_page::Place {
        Some((self.it.day, *from))
    }
}

#[derive(Template)]
#[template(path = "plan.html")]
struct Page<'a> {
    shell: Shell,
    needs_someone: bool,
    /// What an import just added, and what was there already.
    added: Option<usize>,
    skipped: usize,
    /// Without accounts, the page shows how to start.
    is_empty: bool,
    today: Date,
    now: Period,
    bills: Vec<Bill<'a>>,
    before: Option<Neighbor>,
    after: Option<Neighbor>,
    old: Option<Date>,
    cards: Vec<CardView>,
    homes: Vec<HomeView>,
    /// The loans for something else than a house.
    loans: Vec<LoanView>,
    runway: Runway,
    /// What a loan's details can choose from, if they are open.
    choices: Choices,
    funds: Vec<FundView>,
    /// What to save in all, if there are no goals.
    saving: Option<Stepper>,
}

impl Page<'_> {
    fn is_now(&self) -> bool {
        self.after.is_none()
    }

    /// "Dec 23 – Jan 5"
    fn days(&self) -> String {
        span((self.now.start, self.now.end), self.today)
    }

    /// "Safe to spend until Wed, Jan 6"
    fn title(&self) -> String {
        let what = match self.now.left() {
            ..0 => "Over your plan",
            _ if !self.is_now() => return format!("Left over, {}", self.days()),
            _ => "Safe to spend",
        };
        match self.now.next_pay.filter(|_| self.now.by_pay) {
            _ if !self.is_now() => format!("{what}, {}", self.days()),
            Some(day) if day >= self.today => {
                format!("{what} until {}", day.strftime("%a, %b %-d"))
            }
            _ if self.now.by_pay => format!("{what} until payday"),
            _ => format!("{what} in {}", self.now.start.strftime("%B")),
        }
    }

    /// Bills by day. For an earlier plan, that's all of them, and they are paid.
    fn open_bills(&self) -> Vec<&Bill<'_>> {
        let all = self.bills.iter();
        all.filter(|b| !self.is_now() || !b.it.is_paid()).collect()
    }

    /// What is paid already in this plan.
    fn paid_bills(&self) -> Vec<&Bill<'_>> {
        let all = self.bills.iter();
        all.filter(|b| self.is_now() && b.it.is_paid()).collect()
    }

    fn has_open_paid(&self) -> bool {
        self.paid_bills().iter().any(|b| b.is_open)
    }

    /// "Paycheck, Dec 23", or "Income since Dec 23" if there is more than one.
    fn income_words(&self) -> String {
        match self.now.income.as_slice() {
            [(day, ..)] if self.now.by_pay => format!("Paycheck, {}", near(*day, self.today)),
            [(day, ..)] => format!("Income, {}", near(*day, self.today)),
            _ if self.is_now() => format!("Income since {}", near(self.now.start, self.today)),
            _ => "Income".into(),
        }
    }

    /// "In checking now", or since when that is known.
    fn held_words(&self) -> String {
        let place = if self.now.is_checking {
            "checking"
        } else {
            "your accounts"
        };
        match self.old {
            Some(old) => format!("In {place}, {}", near(old, self.today)),
            None => format!("In {place} now"),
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
    let view = |l: &Loan| LoanView::new(l, &now, today, &asked.edit, typed_ref);
    let mut homes: Vec<HomeView> = Vec::new();
    for home in now.loans.iter().filter_map(|l| l.property.as_ref()) {
        if homes.iter().all(|known| known.id != home.id) {
            let all = now.loans.iter();
            let mine = all.filter(|l| l.property.as_ref().is_some_and(|p| p.id == home.id));
            homes.push(HomeView::new(home, &now, mine.map(view).collect()));
        }
    }
    let items = recurring::load(&app.db).await?;
    let others = now.loans.iter().filter(|l| l.property.is_none());
    let page = Page {
        shell: Shell::load(app, headers, csrf).await?,
        needs_someone: connections.iter().any(sync::Status::needs_someone),
        added: asked.added,
        skipped: asked.skipped,
        is_empty: accounts::list(&app.db).await?.is_empty(),
        today,
        cards: cards
            .map(|c| CardView::new(c, &now, today, &asked.edit, typed_ref))
            .collect(),
        loans: others.map(view).collect(),
        homes,
        runway: Runway::new(&now, today, after.is_none()),
        choices,
        funds: funds
            .map(|f| FundView::new(f, &now, today, typed_ref))
            .collect(),
        saving: now.funds.is_empty().then(|| {
            Stepper::new("saving".into(), "This paycheck", &now, saving, most).or_typed(typed_ref)
        }),
        bills: Bill::all(&now, &items, &asked.bill),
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
