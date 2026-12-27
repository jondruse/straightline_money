//! Savings goals. Progress is either an account's balance or what people enter by hand.

use anyhow::Result;
use jiff::{ToSpan, civil::Date};
use sqlx::SqlitePool;

use crate::{
    cycles::days_between,
    money::{Currency, Money},
    now,
};

/// How far back the pace looks, and how much history it needs.
const PACE_DAYS: i64 = 90;
const LEAST_DAYS: i64 = 28;

#[derive(Clone, Debug)]
pub struct Goal {
    pub id: i64,
    pub name: String,
    pub currency: Currency,
    pub target: i64,
    pub saved: i64,
    pub by_day: Option<Date>,
    /// The account that holds the money, and its name.
    pub account: Option<(i64, String)>,
    /// What was saved in an average month lately. Nothing if it's too early to say.
    pub pace: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Reached,
    /// The date has passed.
    Late,
    Behind,
    OnTrack,
    /// It has no date, or it's too early to say.
    Open,
}

impl Goal {
    pub fn money(&self, minor: impl std::borrow::Borrow<i64>) -> Money {
        Money::new(*minor.borrow(), self.currency)
    }

    pub fn remaining(&self) -> i64 {
        self.target.saturating_sub(self.saved).max(0)
    }

    /// From 0 to 100. It only says 100 once the goal is reached.
    pub fn percent(&self) -> i64 {
        let part = i128::from(self.saved.clamp(0, self.target)) * 100;
        (part / i128::from(self.target)) as i64
    }

    /// What to save each month to get there in time.
    pub fn needed(&self, today: Date) -> Option<i64> {
        let by = self.by_day.filter(|day| *day > today)?;
        let months = i64::from(by.year() - today.year()) * 12 + i64::from(by.month())
            - i64::from(today.month());
        // A part of a month is still time to save.
        let months = months + i64::from(by.day() > today.day());
        let remaining = self.remaining();
        (remaining > 0).then(|| up(remaining, months.max(1)))
    }

    /// When it's reached at the current pace, if that's within 50 years.
    pub fn finish(&self, today: Date) -> Option<Date> {
        let pace = self.pace.filter(|p| *p > 0)?;
        let months = up(self.remaining(), pace);
        (months <= 600).then(|| today.saturating_add(months.months()))
    }

    pub fn status(&self, today: Date) -> Status {
        match (self.by_day, self.needed(today), self.pace) {
            _ if self.remaining() == 0 => Status::Reached,
            (Some(by), ..) if by <= today => Status::Late,
            (_, Some(needed), Some(pace)) if pace >= needed => Status::OnTrack,
            (_, Some(_), Some(_)) => Status::Behind,
            _ => Status::Open,
        }
    }
}

impl Goal {
    /// How it's going, in a sentence or two.
    pub fn words(&self, today: Date) -> String {
        if self.remaining() == 0 {
            return "You did it.".into();
        }
        let lately = self.pace.map(|p| format!("{} a month", self.money(p)));
        if let (Some(needed), Some(by)) = (self.needed(today), self.by_day) {
            let needed = self.money(needed);
            let by = by.strftime("%B %-d, %Y");
            let mut words = format!("{needed} a month gets you there by {by}.");
            if let Some(lately) = lately {
                words += &format!(" Lately it’s {lately}.");
            }
            return words;
        }
        match (self.finish(today), lately) {
            (Some(done), Some(lately)) => {
                let done = done.strftime("%B %Y");
                format!("Lately it’s {lately}, so you get there around {done}.")
            }
            _ => format!("{} to go.", self.money(self.remaining())),
        }
    }
}

/// Divides positive numbers and rounds up.
fn up(number: i64, by: i64) -> i64 {
    number / by + i64::from(number % by > 0)
}

/// What was saved in an average month since a day.
fn pace(saved: i64, days: i64) -> Option<i64> {
    let a_month = i128::from(saved) * 30 / i128::from(days.max(1));
    (days >= LEAST_DAYS)
        .then(|| i64::try_from(a_month).ok())
        .flatten()
}

/// All goals: the ones with the nearest date first, and the ones that are reached last.
pub async fn load(db: &SqlitePool, today: Date) -> Result<Vec<Goal>> {
    type Row = (
        i64,
        String,
        String,
        i64,
        Option<String>,
        Option<i64>,
        Option<String>,
    );
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT goals.id, goals.name, goals.currency, target, by_day, account_id, accounts.name
         FROM goals LEFT JOIN accounts ON accounts.id = account_id",
    )
    .fetch_all(db)
    .await?;
    let start = today.saturating_sub(PACE_DAYS.days());
    let mut goals = Vec::with_capacity(rows.len());
    for (id, name, currency, target, by_day, account_id, account) in rows {
        let (saved, pace) = match account_id {
            Some(account) => from_balances(db, account, start).await?,
            None => from_entries(db, id, start, today).await?,
        };
        goals.push(Goal {
            id,
            name,
            currency: currency.parse()?,
            target,
            saved,
            by_day: by_day.map(|d| d.parse()).transpose()?,
            account: account_id.zip(account),
            pace,
        });
    }
    goals.sort_by_key(|g| {
        let day = g.by_day.unwrap_or(Date::MAX);
        (g.remaining() == 0, day, g.name.to_lowercase(), g.id)
    });
    Ok(goals)
}

async fn from_balances(db: &SqlitePool, account: i64, start: Date) -> Result<(i64, Option<i64>)> {
    let latest: Option<(String, i64)> = sqlx::query_as(
        "SELECT day, amount FROM balances WHERE account_id = ? ORDER BY day DESC LIMIT 1",
    )
    .bind(account)
    .fetch_optional(db)
    .await?;
    let Some((last_day, saved)) = latest else {
        return Ok((0, None));
    };
    // The last balance before the start, or else the first one there is.
    let (day, before): (String, i64) = sqlx::query_as(
        "SELECT day, amount FROM balances WHERE account_id = ?1
         ORDER BY day > ?2, CASE WHEN day <= ?2 THEN day END DESC, day LIMIT 1",
    )
    .bind(account)
    .bind(start.to_string())
    .fetch_one(db)
    .await?;
    let days = days_between(day.parse()?, last_day.parse()?);
    Ok((saved, pace(saved.saturating_sub(before), days)))
}

async fn from_entries(
    db: &SqlitePool,
    goal: i64,
    start: Date,
    today: Date,
) -> Result<(i64, Option<i64>)> {
    let entries = entries(db, goal).await?;
    let sum = |from: Date| {
        let after = entries.iter().filter(|e| e.day > from);
        after.fold(0_i64, |sum, e| sum.saturating_add(e.amount))
    };
    let Some(first) = entries.iter().map(|e| e.day).min() else {
        return Ok((0, None));
    };
    // What was there on the first day was saved before, so it says nothing about the pace.
    let start = start.max(first);
    Ok((sum(Date::MIN), pace(sum(start), days_between(start, today))))
}

/// Money that a person put toward a goal, or took out of it.
pub struct Entry {
    pub id: i64,
    pub day: Date,
    pub amount: i64,
}

/// Newest first.
pub async fn entries(db: &SqlitePool, goal: i64) -> Result<Vec<Entry>> {
    let rows: Vec<(i64, String, i64)> = sqlx::query_as(
        "SELECT id, day, amount FROM goal_entries WHERE goal_id = ? ORDER BY day DESC, id DESC",
    )
    .bind(goal)
    .fetch_all(db)
    .await?;
    rows.into_iter()
        .map(|(id, day, amount)| {
            Ok(Entry {
                id,
                day: day.parse()?,
                amount,
            })
        })
        .collect()
}

/// What a person can fill in.
pub struct Details {
    pub name: String,
    pub target: Money,
    pub by_day: Option<Date>,
    pub account_id: Option<i64>,
}

/// Changes a goal or adds one. Returns nothing if another goal has the account.
pub async fn save(db: &SqlitePool, id: Option<i64>, goal: &Details) -> sqlx::Result<Option<i64>> {
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    let taken: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM goals WHERE account_id = ? AND id IS NOT ?)",
    )
    .bind(goal.account_id)
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    if taken {
        return Ok(None);
    }
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO goals (id, name, target, currency, by_day, account_id, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT (id) DO UPDATE SET name = excluded.name, target = excluded.target,
             currency = excluded.currency, by_day = excluded.by_day,
             account_id = excluded.account_id
         RETURNING id",
    )
    .bind(id)
    .bind(&goal.name)
    .bind(goal.target.minor)
    .bind(goal.target.currency.code())
    .bind(goal.by_day.map(|d| d.to_string()))
    .bind(goal.account_id)
    .bind(now())
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Some(id))
}

/// Puts money in, or takes it out if it's negative. Returns false if there isn't that much in
/// it, or if an account keeps count.
pub async fn add_money(db: &SqlitePool, goal: i64, day: Date, amount: i64) -> sqlx::Result<bool> {
    let added = sqlx::query(
        "INSERT INTO goal_entries (goal_id, day, amount, created_at)
         SELECT id, ?1, ?2, ?3 FROM goals WHERE id = ?4 AND account_id IS NULL AND ?2 <> 0
             AND ?2 + (SELECT COALESCE(SUM(amount), 0) FROM goal_entries WHERE goal_id = ?4) >= 0",
    )
    .bind(day.to_string())
    .bind(amount)
    .bind(now())
    .bind(goal)
    .execute(db)
    .await?;
    Ok(added.rows_affected() > 0)
}

pub async fn delete_entry(db: &SqlitePool, goal: i64, entry: i64) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM goal_entries WHERE id = ? AND goal_id = ?")
        .bind(entry)
        .bind(goal)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn delete(db: &SqlitePool, id: i64) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM goals WHERE id = ?")
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    fn goal(target: i64, saved: i64, by_day: Option<Date>, pace: Option<i64>) -> Goal {
        Goal {
            id: 1,
            name: "Trip".into(),
            currency: Currency::USD,
            target,
            saved,
            by_day,
            account: None,
            pace,
        }
    }

    #[test]
    fn says_what_is_needed_and_when_it_is_done() {
        let today = date(2026, 12, 26);
        let june = Some(date(2027, 6, 26));
        let trip = |pace| goal(100_000, 40_000, june, pace);
        assert_eq!(trip(None).needed(today), Some(10_000));
        assert_eq!(trip(None).status(today), Status::Open);
        assert_eq!(trip(Some(10_000)).status(today), Status::OnTrack);
        assert_eq!(trip(Some(9_999)).status(today), Status::Behind);
        assert_eq!(trip(Some(-5)).finish(today), None);
        assert_eq!(trip(Some(10_000)).finish(today), june);
        assert_eq!(trip(Some(1)).finish(today), None);
        // A few days are still a month's saving.
        let soon = goal(100, 1, Some(date(2026, 12, 30)), None);
        assert_eq!(soon.needed(today), Some(99));
        let late = goal(100, 1, Some(today), Some(50));
        assert_eq!(
            (late.needed(today), late.status(today)),
            (None, Status::Late)
        );
        let done = goal(100, 250, june, None);
        assert_eq!((done.status(today), done.percent()), (Status::Reached, 100));
        assert_eq!(goal(1_000, 999, None, None).percent(), 99);
        assert_eq!(goal(1_000, -50, None, None).percent(), 0);
    }
}
