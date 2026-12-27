//! The flex budget: fixed bills, occasional costs that are saved up for, and one number for
//! everything else.

use std::collections::HashMap;

use anyhow::{Context, Result};
use jiff::{ToSpan, civil::Date};
use sqlx::{QueryBuilder, Sqlite, SqlitePool};

use crate::{
    accounts,
    money::{Currency, Money},
    recurring::{self, Item, State},
    transactions::FLOW,
};

/// Which part of the budget a category belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Fixed,
    Occasional,
    Flexible,
}

impl Part {
    pub const ALL: [Self; 3] = [Self::Fixed, Self::Occasional, Self::Flexible];

    /// The name used in the database and in forms.
    pub fn name(self) -> &'static str {
        match self {
            Self::Fixed => "fixed",
            Self::Occasional => "occasional",
            Self::Flexible => "flexible",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.name() == name)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Fixed => "Fixed",
            Self::Occasional => "Occasional",
            Self::Flexible => "Flexible",
        }
    }
}

/// A spending category, and how the budget treats it.
#[derive(Clone, Debug)]
pub struct Category {
    pub id: i64,
    pub name: String,
    pub look: String,
    pub part: Part,
}

/// What was planned and what was spent, in the currency's smallest unit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sums {
    pub planned: i64,
    pub spent: i64,
}

impl Sums {
    pub fn remaining(self) -> i64 {
        self.planned.saturating_sub(self.spent)
    }

    fn add(&mut self, other: Self) {
        self.planned = self.planned.saturating_add(other.planned);
        self.spent = self.spent.saturating_add(other.spent);
    }
}

/// A bill, or fixed spending that no known bill explains.
pub struct FixedLine {
    pub item: Option<i64>,
    pub name: String,
    pub look: String,
    pub sums: Sums,
    /// The next day in this month that it should charge.
    pub due: Option<Date>,
}

pub struct OccasionalLine {
    pub category: Category,
    /// What is set aside each month.
    pub monthly: i64,
    /// What earlier months left over, or spent too much.
    pub carried: i64,
    pub spent: i64,
}

impl OccasionalLine {
    pub fn sums(&self) -> Sums {
        Sums {
            planned: self.monthly.saturating_add(self.carried),
            spent: self.spent,
        }
    }
}

pub struct FlexibleLine {
    /// Nothing for spending without a category.
    pub category: Option<Category>,
    pub spent: i64,
}

pub struct Budget {
    /// Its first day.
    pub month: Date,
    pub currency: Currency,
    pub fixed: Vec<FixedLine>,
    pub occasional: Vec<OccasionalLine>,
    pub flexible: Vec<FlexibleLine>,
    /// The one number, if someone has set it.
    pub number: Option<i64>,
}

impl Budget {
    pub fn money(&self, minor: impl std::borrow::Borrow<i64>) -> Money {
        Money::new(*minor.borrow(), self.currency)
    }

    pub fn sums(&self, part: Part) -> Sums {
        let mut sums = Sums::default();
        match part {
            Part::Fixed => self.fixed.iter().for_each(|l| sums.add(l.sums)),
            Part::Occasional => self.occasional.iter().for_each(|l| sums.add(l.sums())),
            Part::Flexible => {
                let spent = self.flexible.iter().map(|l| l.spent);
                sums.planned = self.number.unwrap_or(0);
                sums.spent = spent.fold(0, i64::saturating_add);
            }
        }
        sums
    }

    pub fn total(&self) -> Sums {
        let mut sums = Sums::default();
        Part::ALL.iter().for_each(|p| sums.add(self.sums(*p)));
        sums
    }

    pub fn last_day(&self) -> Date {
        self.month.last_of_month()
    }

    /// Days left in this month, today included. Nothing for other months.
    pub fn days_left(&self, today: Date) -> Option<i64> {
        (first(today) == self.month).then(|| i64::from(self.last_day().day() - today.day()) + 1)
    }

    /// What is left of the flexible number for each day that is left.
    pub fn a_day(&self, today: Date) -> Option<i64> {
        let remaining = self.sums(Part::Flexible).remaining();
        let days = self.days_left(today)?;
        (self.number.is_some() && remaining > 0).then(|| remaining / days)
    }
}

/// The first day of a day's month.
pub fn first(day: Date) -> Date {
    day.first_of_month()
}

/// Reads "2026-12".
pub fn read_month(text: &str) -> Option<Date> {
    let is_short = text.len() == 7;
    is_short.then(|| format!("{text}-01").parse().ok())?
}

/// The month to suggest a budget for. Late in a month, that's the next one.
pub fn month_to_plan(today: Date) -> Date {
    first(today.saturating_add(6.days()))
}

struct Spent {
    month: Date,
    category: Option<i64>,
    item: Option<i64>,
    minor: i64,
}

/// Everything that budgets are made of. One load answers for any month.
pub struct Books {
    pub currency: Currency,
    pub categories: Vec<Category>,
    items: Vec<Item>,
    spent: Vec<Spent>,
    income: HashMap<Date, i64>,
    numbers: Vec<(Date, i64)>,
    set_aside: Vec<(i64, Date, i64)>,
    pub oldest: Option<Date>,
    today: Date,
}

impl Books {
    pub async fn load(db: &SqlitePool, today: Date) -> Result<Self> {
        let currency = accounts::main_currency(db).await?;
        let code = currency.code();
        let rows: Vec<(i64, String, String, String)> = sqlx::query_as(
            "SELECT id, name, look, budget FROM categories WHERE kind = 'spending' ORDER BY name",
        )
        .fetch_all(db)
        .await?;
        let categories = rows
            .into_iter()
            .map(|(id, name, look, part)| {
                let part = Part::from_name(&part).context("a category has an unknown part")?;
                Ok(Category {
                    id,
                    name,
                    look,
                    part,
                })
            })
            .collect::<Result<_>>()?;

        let mut query = QueryBuilder::<Sqlite>::new("SELECT substr(t.day, 1, 7) AS month, ");
        query.push(FLOW).push(
            " AS flow, t.category_id, t.recurring_id, SUM(t.amount)
             FROM transactions t JOIN accounts a ON a.id = t.account_id
             LEFT JOIN categories c ON c.id = t.category_id
             WHERE a.tracked = 1 AND t.gone_at IS NULL AND flow IS NOT NULL AND t.currency = ",
        );
        query
            .push_bind(code.to_owned())
            .push(" GROUP BY month, flow, t.category_id, t.recurring_id");
        type Row = (String, String, Option<i64>, Option<i64>, i64);
        let rows: Vec<Row> = query.build_query_as().fetch_all(db).await?;
        let mut spent = Vec::new();
        let mut income: HashMap<Date, i64> = HashMap::new();
        for (month, flow, category, item, minor) in rows {
            let month = read_month(&month).context("a transaction has an unreadable day")?;
            if flow == "in" {
                *income.entry(month).or_default() += minor;
            } else {
                spent.push(Spent {
                    month,
                    category,
                    item,
                    minor: -minor,
                });
            }
        }

        let numbers: Vec<(String, i64)> = sqlx::query_as(
            "SELECT month, amount FROM budget_flexible WHERE currency = ? ORDER BY month",
        )
        .bind(code)
        .fetch_all(db)
        .await?;
        let set_aside: Vec<(i64, String, i64)> = sqlx::query_as(
            "SELECT category_id, month, amount FROM budget_occasional WHERE currency = ?
             ORDER BY month",
        )
        .bind(code)
        .fetch_all(db)
        .await?;
        let mut items = recurring::load(db).await?;
        items.retain(|i| {
            i.currency == currency && matches!(i.state, State::Active | State::Cancelled)
        });
        Ok(Self {
            currency,
            categories,
            items,
            spent,
            income,
            numbers: numbers
                .into_iter()
                .map(|(month, minor)| Ok((month.parse()?, minor)))
                .collect::<Result<_>>()?,
            set_aside: set_aside
                .into_iter()
                .map(|(id, month, minor)| Ok((id, month.parse()?, minor)))
                .collect::<Result<_>>()?,
            oldest: recurring::oldest(db).await?,
            today,
        })
    }

    /// The flexible number that holds in a month.
    pub fn number(&self, month: Date) -> Option<i64> {
        let set = self.numbers.iter().rfind(|(from, _)| *from <= month);
        set.map(|(_, minor)| *minor)
    }

    /// What is set aside for a category in a month.
    pub fn monthly(&self, category: i64, month: Date) -> Option<i64> {
        let mut all = self.set_aside.iter();
        let set = all.rfind(|(id, from, _)| *id == category && *from <= month);
        set.map(|(_, _, minor)| *minor)
    }

    fn part(&self, spent: &Spent) -> Part {
        if spent.item.is_some_and(|id| self.item(id).is_some()) {
            return Part::Fixed;
        }
        let id = spent.category;
        let category = self.categories.iter().find(|c| Some(c.id) == id);
        category.map_or(Part::Flexible, |c| c.part)
    }

    fn item(&self, id: i64) -> Option<&Item> {
        self.items.iter().find(|i| i.id == id)
    }

    /// Spending in a month that belongs to a part, and not to a known bill.
    fn in_part(&self, part: Part, month: Date) -> Vec<(Option<i64>, i64)> {
        let mut found: Vec<(Option<i64>, i64)> = Vec::new();
        for spent in self.spent.iter().filter(|s| s.month == month) {
            let is_bill = spent.item.is_some_and(|id| self.item(id).is_some());
            if is_bill || self.part(spent) != part {
                continue;
            }
            match found.iter_mut().find(|(c, _)| *c == spent.category) {
                Some((_, sum)) => *sum = sum.saturating_add(spent.minor),
                None => found.push((spent.category, spent.minor)),
            }
        }
        found.sort_by_key(|(_, sum)| -sum);
        found
    }

    fn category(&self, id: Option<i64>) -> Option<&Category> {
        self.categories.iter().find(|c| Some(c.id) == id)
    }

    pub fn month(&self, month: Date) -> Budget {
        let mut fixed: Vec<FixedLine> = self
            .items
            .iter()
            .filter_map(|item| {
                let mine = self.spent.iter().filter(|s| s.month == month);
                let spent = mine
                    .filter(|s| s.item == Some(item.id))
                    .fold(0_i64, |sum, s| sum.saturating_add(s.minor));
                let (planned, due) = item.planned(month, month.last_of_month(), self.today);
                (planned != 0 || spent != 0).then(|| FixedLine {
                    item: Some(item.id),
                    name: item.name.clone(),
                    look: item.look().to_owned(),
                    sums: Sums { planned, spent },
                    due,
                })
            })
            .collect();
        fixed.sort_by_key(|l| (-l.sums.planned, l.name.clone()));
        for (id, spent) in self.in_part(Part::Fixed, month) {
            if let Some(category) = self.category(id) {
                fixed.push(FixedLine {
                    item: None,
                    name: format!("Other {}", category.name.to_lowercase()),
                    look: category.look.clone(),
                    sums: Sums { planned: 0, spent },
                    due: None,
                });
            }
        }

        let occasional = self
            .categories
            .iter()
            .filter(|c| c.part == Part::Occasional)
            .map(|category| {
                let spent = |month| {
                    let all = self.in_part(Part::Occasional, month);
                    let mine = all.iter().find(|(id, _)| *id == Some(category.id));
                    mine.map_or(0, |(_, sum)| *sum)
                };
                // From the first month with a plan up to the one before this.
                let mut carried = 0_i64;
                let start = self.set_aside.iter().find(|(id, ..)| *id == category.id);
                let mut at = start.map_or(month, |(_, from, _)| *from);
                while at < month {
                    let plan = self.monthly(category.id, at).unwrap_or(0);
                    carried = carried.saturating_add(plan).saturating_sub(spent(at));
                    at = at.saturating_add(1.month());
                }
                OccasionalLine {
                    category: category.clone(),
                    monthly: self.monthly(category.id, month).unwrap_or(0),
                    carried,
                    spent: spent(month),
                }
            })
            .collect();

        let flexible = self.in_part(Part::Flexible, month).into_iter();
        Budget {
            month,
            currency: self.currency,
            fixed,
            occasional,
            flexible: flexible
                .map(|(id, spent)| FlexibleLine {
                    category: self.category(id).cloned(),
                    spent,
                })
                .collect(),
            number: self.number(month),
        }
    }

    /// Up to three full months before this one.
    fn full_months(&self) -> Vec<Date> {
        let this = first(self.today);
        (1..=3)
            .map(|back| this.saturating_sub(back.months()))
            .filter(|month| self.oldest.is_some_and(|day| day <= *month))
            .collect()
    }

    fn usual(&self, of: impl Fn(Date) -> i64) -> Option<i64> {
        let months = self.full_months();
        let sum: i128 = months.iter().map(|m| i128::from(of(*m))).sum();
        let count = i128::try_from(months.len()).ok()?;
        i64::try_from(sum.checked_div(count)?).ok()
    }

    /// What people usually spend in a month without a plan for it.
    pub fn usual_flexible(&self) -> Option<Money> {
        let spent = |month| {
            let all = self.in_part(Part::Flexible, month);
            all.iter().fold(0_i64, |sum, s| sum.saturating_add(s.1))
        };
        self.usual(spent).map(|m| Money::new(m, self.currency))
    }

    /// What usually comes in in a month.
    pub fn usual_income(&self) -> Option<Money> {
        let came_in = |month| self.income.get(&month).copied().unwrap_or(0);
        let usual = self.usual(came_in).filter(|m| *m > 0);
        usual.map(|m| Money::new(m, self.currency))
    }

    /// Spending in one category in an average month of the last year, for occasional costs.
    pub fn usual_for(&self, category: i64) -> Option<Money> {
        let year = self.today.saturating_sub(1.year());
        let start = self.oldest?.max(year);
        let months = i64::from((self.today - start).get_days()) / 30;
        let mine = self.spent.iter().filter(|s| {
            s.category == Some(category) && s.month >= first(start) && s.item.is_none()
        });
        let sum = mine.fold(0_i64, |sum, s| sum.saturating_add(s.minor));
        (months > 0 && sum > 0).then(|| Money::new(sum / months, self.currency))
    }
}

/// What someone wants from a month on.
pub struct Plan {
    pub month: Date,
    pub number: Money,
    /// Each category's part, and what to set aside for it if it's occasional.
    pub categories: Vec<(i64, Part, Money)>,
}

pub async fn save(db: &SqlitePool, plan: &Plan) -> sqlx::Result<()> {
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    let month = plan.month.to_string();
    let code = plan.number.currency.code();
    // The new numbers replace any that were set for later.
    sqlx::query("DELETE FROM budget_flexible WHERE month >= ?")
        .bind(&month)
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO budget_flexible (month, amount, currency) VALUES (?, ?, ?)")
        .bind(&month)
        .bind(plan.number.minor)
        .bind(code)
        .execute(&mut *tx)
        .await?;
    for (id, part, amount) in &plan.categories {
        sqlx::query("UPDATE categories SET budget = ? WHERE id = ?")
            .bind(part.name())
            .bind(id)
            .execute(&mut *tx)
            .await?;
        // A category that is no longer occasional starts over if it ever is again.
        let from = if *part == Part::Occasional {
            &month
        } else {
            ""
        };
        sqlx::query("DELETE FROM budget_occasional WHERE category_id = ? AND month >= ?")
            .bind(id)
            .bind(from)
            .execute(&mut *tx)
            .await?;
        if *part == Part::Occasional {
            sqlx::query(
                "INSERT INTO budget_occasional (category_id, month, amount, currency)
                 SELECT id, ?, ?, ? FROM categories WHERE id = ?",
            )
            .bind(&month)
            .bind(amount.minor)
            .bind(code)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        }
    }
    tx.commit().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    #[test]
    fn plans_the_next_month_when_this_one_is_nearly_over() {
        assert_eq!(month_to_plan(date(2026, 12, 26)), date(2027, 1, 1));
        assert_eq!(month_to_plan(date(2026, 12, 25)), date(2026, 12, 1));
        assert_eq!(read_month("2026-12"), Some(date(2026, 12, 1)));
        for bad in ["", "2026-13", "2026-1", "2026-12-01", "12-2026"] {
            assert_eq!(read_month(bad), None, "{bad}");
        }
    }
}
