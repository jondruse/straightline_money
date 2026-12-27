//! What came in and what was spent, by day and category, in the main currency.

use anyhow::Result;
use jiff::civil::Date;
use sqlx::{QueryBuilder, Sqlite, SqlitePool};

use crate::{
    accounts, categories,
    money::{Currency, Money},
    transactions::FLOW,
};

struct Row {
    day: Date,
    category: Option<i64>,
    /// What was spent, or what came in.
    minor: i64,
    comes_in: bool,
}

pub struct Spending {
    pub currency: Currency,
    pub categories: Vec<categories::Category>,
    rows: Vec<Row>,
}

/// Which spending to count: everything, or one category. The inner `None` is spending
/// without a category.
pub type Only = Option<Option<i64>>;

impl Spending {
    pub async fn load(db: &SqlitePool) -> Result<Self> {
        let currency = accounts::main_currency(db).await?;
        let mut query = QueryBuilder::<Sqlite>::new("SELECT t.day, t.category_id, ");
        query.push(FLOW).push(
            " AS flow, SUM(t.amount) FROM transactions t JOIN accounts a ON a.id = t.account_id
             LEFT JOIN categories c ON c.id = t.category_id
             WHERE a.tracked = 1 AND t.gone_at IS NULL AND flow IS NOT NULL AND t.currency = ",
        );
        query
            .push_bind(currency.code().to_owned())
            .push(" GROUP BY t.day, t.category_id, flow ORDER BY t.day");
        let rows: Vec<(String, Option<i64>, String, i64)> =
            query.build_query_as().fetch_all(db).await?;
        let rows = rows
            .into_iter()
            .map(|(day, category, flow, sum)| {
                let comes_in = flow == "in";
                Ok(Row {
                    day: day.parse()?,
                    category,
                    minor: if comes_in { sum } else { sum.saturating_neg() },
                    comes_in,
                })
            })
            .collect::<Result<_>>()?;
        Ok(Self {
            currency,
            categories: categories::all(db).await?,
            rows,
        })
    }

    pub fn money(&self, minor: i64) -> Money {
        Money::new(minor, self.currency)
    }

    /// The first day with anything on it.
    pub fn oldest(&self) -> Option<Date> {
        self.rows.first().map(|r| r.day)
    }

    /// What was spent between two days, both included.
    pub fn spent(&self, from: Date, to: Date, only: Only) -> i64 {
        let mine = self.rows.iter().filter(|r| {
            !r.comes_in && (from..=to).contains(&r.day) && only.is_none_or(|c| c == r.category)
        });
        mine.fold(0, |sum, r| sum.saturating_add(r.minor))
    }

    pub fn came_in(&self, from: Date, to: Date) -> i64 {
        let mine = self.rows.iter();
        mine.filter(|r| r.comes_in && (from..=to).contains(&r.day))
            .fold(0, |sum, r| sum.saturating_add(r.minor))
    }

    /// The same for each category that has any, the largest first.
    pub fn by_category(&self, from: Date, to: Date) -> Vec<(Option<i64>, i64)> {
        let mut found: Vec<(Option<i64>, i64)> = Vec::new();
        for row in &self.rows {
            if row.comes_in || !(from..=to).contains(&row.day) {
                continue;
            }
            match found.iter_mut().find(|(c, _)| *c == row.category) {
                Some((_, sum)) => *sum = sum.saturating_add(row.minor),
                None => found.push((row.category, row.minor)),
            }
        }
        found.sort_by_key(|(id, sum)| (sum.saturating_neg(), *id));
        found
    }
}

/// The same day in the month before, or its last day.
pub fn month_before(day: Date) -> Date {
    day.saturating_sub(jiff::ToSpan::months(1))
}
