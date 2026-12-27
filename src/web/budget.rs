//! The flex budget, and the form that sets it.

use std::collections::HashMap;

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
    pages::{self, Shell, today},
    render, render_with_problems, typed_amount,
};
use crate::{
    budget::{self, Books, Budget, Category, Part, Plan, Sums},
    goals,
    money::Money,
    ui,
};

const PAGE: &str = "/budget";

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Month {
    /// Such as 2026-12.
    month: String,
}

#[derive(Template)]
#[template(path = "budget.html")]
struct Page {
    shell: Shell,
    today: Date,
    budget: Budget,
    previous: Option<Date>,
    next: Option<Date>,
}

impl Page {
    /// Its name in the address bar.
    fn key(&self, month: impl std::borrow::Borrow<Date>) -> String {
        month.borrow().strftime("%Y-%m").to_string()
    }

    fn is_over(&self) -> bool {
        self.budget.last_day() < self.today
    }

    /// Only this month and the next can be planned.
    fn can_plan(&self) -> bool {
        !self.is_over()
    }

    /// "$20.00", or "$20.00 over".
    fn left(&self, sums: impl std::borrow::Borrow<Sums>) -> String {
        left(self.budget.money(sums.borrow().remaining()))
    }

    fn is_flexible(&self, part: &Part) -> bool {
        *part == Part::Flexible
    }
}

/// "$20.00", or "$20.00 over".
pub fn left(money: Money) -> String {
    if money.minor < 0 {
        let over = Money::new(money.minor.saturating_neg(), money.currency);
        format!("{over} over")
    } else {
        money.to_string()
    }
}

pub async fn page(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Query(query): Query<Month>,
) -> Result {
    let today = today();
    let books = Books::load(&app.db, today).await?;
    let this = budget::first(today);
    let last = this.saturating_add(1.month());
    let first = books.oldest.map_or(this, budget::first).min(this);
    let month = budget::read_month(&query.month)
        .unwrap_or(this)
        .clamp(first, last);
    render(Page {
        shell: Shell::load(&app, &headers, csrf).await?,
        today,
        budget: books.month(month),
        previous: (month > first).then(|| month.saturating_sub(1.month())),
        next: (month < last).then(|| month.saturating_add(1.month())),
    })
}

/// One category in the form.
struct Choice {
    category: Category,
    amount: String,
    usual: Option<Money>,
    problem: bool,
}

#[derive(Template)]
#[template(path = "budget_plan.html")]
struct PlanPage {
    shell: Shell,
    month: Date,
    number: String,
    problem: Option<&'static str>,
    usual: Option<Money>,
    choices: Vec<Choice>,
    income: Option<Money>,
    bills: Money,
    occasional: Money,
    goals: Money,
}

impl PlanPage {
    fn key(&self) -> String {
        self.month.strftime("%Y-%m").to_string()
    }

    fn size(&self, money: &Money) -> Money {
        Money::new(money.minor.saturating_abs(), money.currency)
    }

    /// What is left of the usual income for flexible spending.
    fn room(&self) -> Option<Money> {
        let mut room = self.income?;
        for part in [self.bills, self.occasional, self.goals] {
            room.minor = room.minor.saturating_sub(part.minor);
        }
        Some(room)
    }
}

type Fields = HashMap<String, String>;

/// This month or the next, whichever was asked for or makes sense today.
fn month_to_plan(text: &str) -> Date {
    let this = budget::first(today());
    let asked =
        budget::read_month(text).filter(|m| *m == this || *m == this.saturating_add(1.month()));
    asked.unwrap_or_else(|| budget::month_to_plan(today()))
}

async fn show(
    app: &App,
    headers: &HeaderMap,
    csrf: String,
    month: Date,
    typed: Option<&Fields>,
) -> Result {
    let books = Books::load(&app.db, today()).await?;
    let budget = books.month(month);
    let money = |minor| Money::new(minor, books.currency);
    let text = |name: String| {
        typed
            .and_then(|t| t.get(&name))
            .map(|t| t.trim().to_owned())
    };
    let choices = books.categories.iter().map(|category| {
        let mut category = category.clone();
        let part = text(format!("part-{}", category.id));
        category.part = part
            .and_then(|p| Part::from_name(&p))
            .unwrap_or(category.part);
        let set = books.monthly(category.id, month).filter(|m| *m > 0);
        let amount = text(format!("amount-{}", category.id))
            .unwrap_or_else(|| set.map(|m| ui::plain(money(m))).unwrap_or_default());
        Choice {
            problem: category.part == Part::Occasional
                && !amount.is_empty()
                && typed_amount(&amount, books.currency).is_none(),
            usual: books.usual_for(category.id),
            amount,
            category,
        }
    });
    let saved = goals::load(&app.db, today()).await?;
    let needed = saved
        .iter()
        .filter(|g| g.currency == books.currency)
        .filter_map(|g| g.needed(today()));
    let number = text("number".into());
    let page = PlanPage {
        shell: Shell::load(app, headers, csrf).await?,
        month,
        problem: number
            .as_ref()
            .filter(|n| typed_amount(n, books.currency).is_none())
            .map(|_| "Enter an amount, such as 900."),
        number: number.unwrap_or_else(|| {
            let set = budget.number.map(|m| ui::plain(money(m)));
            set.unwrap_or_default()
        }),
        usual: books.usual_flexible().filter(|m| m.minor > 0),
        choices: choices.collect(),
        income: books.usual_income(),
        bills: money(budget.sums(Part::Fixed).planned),
        occasional: money(budget.occasional.iter().map(|l| l.monthly).sum()),
        goals: money(needed.fold(0, i64::saturating_add)),
    };
    if typed.is_some() {
        render_with_problems(page)
    } else {
        render(page)
    }
}

pub async fn plan_page(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Query(query): Query<Month>,
) -> Result {
    show(&app, &headers, csrf, month_to_plan(&query.month), None).await
}

pub async fn save_plan(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Form(fields): Form<Fields>,
) -> Result {
    let asked = fields.get("month").map_or("", String::as_str);
    let month = month_to_plan(asked);
    if month.strftime("%Y-%m").to_string() != asked {
        // The form was open for so long that its month is over.
        return Ok(pages::stale_form());
    }
    let books = Books::load(&app.db, today()).await?;
    let text = |name: &str| fields.get(name).map_or("", |t| t.trim());
    let number = typed_amount(text("number"), books.currency);
    let mut categories = Some(Vec::new());
    for category in &books.categories {
        // Without a choice it stays as it is.
        let part = Part::from_name(text(&format!("part-{}", category.id)));
        let amount = match text(&format!("amount-{}", category.id)) {
            amount if amount.is_empty() || part != Some(Part::Occasional) => {
                Some(Money::new(0, books.currency))
            }
            amount => typed_amount(amount, books.currency),
        };
        match (part, amount) {
            (None, _) => {}
            (Some(part), Some(amount)) => {
                if let Some(all) = &mut categories {
                    all.push((category.id, part, amount));
                }
            }
            (Some(_), None) => categories = None,
        }
    }
    let (Some(number), Some(categories)) = (number, categories) else {
        return show(&app, &headers, csrf, month, Some(&fields)).await;
    };
    let plan = Plan {
        month,
        number,
        categories,
    };
    budget::save(&app.db, &plan).await?;
    Ok(Redirect::to(&format!("{PAGE}?month={asked}")).into_response())
}
