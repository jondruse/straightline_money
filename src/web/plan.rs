//! The plan until the next payday, and earlier ones.

use askama::Template;
use axum::{
    Extension, Form,
    extract::{Query, State},
    http::HeaderMap,
    response::{IntoResponse, Redirect},
};
use jiff::{ToSpan, civil::Date};
use serde::Deserialize;

use super::{
    App, AppState, Csrf, Result, Token,
    chart::{self, Plot},
    pages::{Shell, today},
    render, render_with_problems, typed_amount,
};
use crate::{
    money::{Currency, Money},
    plan::{self, Choice, Period, Plan, When},
};

/// How far back the chart of what the cards owe goes.
const CHART_MONTHS: i64 = 6;

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Asked {
    /// The first day of a period.
    from: String,
}

/// The form, as it was typed.
#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Fields {
    saving: String,
    pay_down: String,
}

#[derive(Default)]
struct Problems {
    saving: Option<&'static str>,
    pay_down: Option<&'static str>,
}

/// What the cards owe over time.
struct Debt {
    plot: Plot,
    first: Date,
    middle: Date,
    now: Money,
    /// Since the first day. Less is better.
    change: Money,
}

impl Debt {
    fn new(plan: &Plan, currency: Currency, today: Date) -> Option<Self> {
        let days = plan.debt(today.saturating_sub(CHART_MONTHS.months()));
        let (first, now) = (*days.first()?, days.last()?.1);
        if days.len() < 2 {
            return None;
        }
        let points: Vec<(String, i64)> = days
            .iter()
            .map(|(day, minor)| (format!("Owed on {}", day.strftime("%B %-d")), *minor))
            .collect();
        Some(Self {
            plot: chart::plot(currency, &points, &[], points.len() - 1, true),
            first: first.0,
            middle: days[days.len() / 2].0,
            now: Money::new(now, currency),
            change: Money::new(now.saturating_sub(first.1), currency),
        })
    }
}

#[derive(Template)]
#[template(path = "plan.html")]
struct Page {
    shell: Shell,
    today: Date,
    now: Period,
    before: Option<Date>,
    after: Option<Date>,
    old: Option<Date>,
    debt: Option<Debt>,
    fields: Fields,
    problems: Problems,
}

impl Page {
    fn is_now(&self) -> bool {
        self.after.is_none()
    }
}

async fn show(
    app: &App,
    headers: &HeaderMap,
    csrf: String,
    from: Option<Date>,
    typed: Option<(Fields, Problems)>,
) -> Result {
    let today = today();
    let plan = Plan::load(&app.db, today).await?;
    let (now, before, after) = plan.from(from);
    let has_problems = typed.is_some();
    let (fields, problems) = typed.unwrap_or_else(|| {
        let plain = |minor: i64| crate::ui::plain(now.money(minor));
        let fields = Fields {
            saving: plain(now.saving().max(0)),
            pay_down: plain(now.pay_down()),
        };
        (fields, Problems::default())
    });
    let page = Page {
        shell: Shell::load(app, headers, csrf).await?,
        today,
        debt: Debt::new(&plan, now.currency, today).filter(|_| after.is_none()),
        now,
        before,
        after,
        old: plan.old(),
        fields,
        problems,
    };
    if has_problems {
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
    show(&app, &headers, csrf, asked.from.parse().ok(), None).await
}

pub async fn choose(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Form(fields): Form<Fields>,
) -> Result {
    const WORDS: &str = "Enter an amount, such as 200.";
    let now = Plan::load(&app.db, today()).await?.now();
    let read = |text: &str| match text.trim() {
        "" => Some(None),
        text => typed_amount(text, now.currency).map(|m| Some(m.minor)),
    };
    let (saving, pay_down) = (read(&fields.saving), read(&fields.pay_down));
    let (Some(saving), Some(pay_down)) = (saving, pay_down) else {
        let problems = Problems {
            saving: saving.is_none().then_some(WORDS),
            pay_down: pay_down.is_none().then_some(WORDS),
        };
        return show(&app, &headers, csrf, None, Some((fields, problems))).await;
    };
    // The usual amount stays the usual one, so it follows new transfers and goals.
    let is_usual = now.choice.saving.is_none() && saving == Some(now.saving().max(0));
    let choice = Choice {
        saving: saving.filter(|_| !is_usual),
        pay_down: pay_down.unwrap_or(0),
    };
    plan::choose(&app.db, now.start, now.currency, choice).await?;
    Ok(Redirect::to("/plan").into_response())
}

/// Where this page was before.
pub async fn moved() -> Redirect {
    Redirect::permanent("/plan")
}
