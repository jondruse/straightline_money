//! What was spent on each day, in the main currency.

use anyhow::Result;
use jiff::civil::Date;
use sqlx::{QueryBuilder, Sqlite, SqlitePool};

use crate::{
    accounts,
    money::{Currency, Money},
    transactions::FLOW,
};

pub struct Spending {
    pub currency: Currency,
    oldest: Option<Date>,
    /// Without recurring payments and payments to loans, which plans count on their own.
    days: Vec<(Date, i64)>,
}

impl Spending {
    pub async fn load(db: &SqlitePool) -> Result<Self> {
        let currency = accounts::main_currency(db).await?;
        let mut query = QueryBuilder::<Sqlite>::new(
            "SELECT day, SUM(amount) FILTER (WHERE flow = 'out' AND NOT is_planned) FROM (
                 SELECT t.day, t.amount, r.id IS NOT NULL OR t.loan_id IS NOT NULL AS is_planned, ",
        );
        query.push(FLOW).push(
            " AS flow FROM transactions t JOIN accounts a ON a.id = t.account_id
             LEFT JOIN categories c ON c.id = t.category_id
             LEFT JOIN recurring r ON r.id = t.recurring_id AND r.state IN ('active', 'cancelled')
             WHERE a.tracked = 1 AND t.gone_at IS NULL AND t.currency = ",
        );
        query
            .push_bind(currency.code().to_owned())
            .push(") WHERE flow IS NOT NULL GROUP BY day ORDER BY day");
        let rows: Vec<(String, Option<i64>)> = query.build_query_as().fetch_all(db).await?;
        let days = rows
            .into_iter()
            .map(|(day, sum)| Ok((day.parse()?, sum.unwrap_or(0).saturating_neg())))
            .collect::<Result<Vec<(Date, i64)>>>()?;
        Ok(Self {
            currency,
            oldest: days.first().map(|(day, _)| *day),
            days,
        })
    }

    pub fn money(&self, minor: i64) -> Money {
        Money::new(minor, self.currency)
    }

    /// The first day with any income or spending.
    pub fn oldest(&self) -> Option<Date> {
        self.oldest
    }

    /// What was spent between two days, both included.
    pub fn spent(&self, from: Date, to: Date) -> i64 {
        let mine = self.days.iter().filter(|(d, _)| (from..=to).contains(d));
        mine.fold(0, |sum, (_, minor)| sum.saturating_add(*minor))
    }
}

/// The same day in the month before, or its last day.
pub fn month_before(day: Date) -> Date {
    day.saturating_sub(jiff::ToSpan::months(1))
}
