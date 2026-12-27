//! The two piles of a pay period, in full.

use askama::Template;
use axum::{
    Extension,
    extract::{Query, State},
    http::HeaderMap,
};
use jiff::civil::Date;
use serde::Deserialize;

use super::{
    AppState, Csrf, Result, Token,
    pages::{Shell, today},
    render,
};
use crate::piles::{Period, Piles, When};

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Asked {
    /// The first day of a period.
    from: String,
}

#[derive(Template)]
#[template(path = "budget.html")]
struct Page {
    shell: Shell,
    today: Date,
    now: Period,
    before: Option<Date>,
    after: Option<Date>,
}

impl Page {
    fn is_now(&self) -> bool {
        self.after.is_none()
    }
}

pub async fn page(
    State(app): AppState,
    Extension(Csrf(csrf)): Token,
    headers: HeaderMap,
    Query(asked): Query<Asked>,
) -> Result {
    let today = today();
    let piles = Piles::load(&app.db, today).await?;
    let (now, before, after) = piles.from(asked.from.parse().ok());
    render(Page {
        shell: Shell::load(&app, &headers, csrf).await?,
        today,
        now,
        before,
        after,
    })
}
