//! Categories, and the rules that choose them.
//!
//! A person's choice always wins. After that comes the rule with the longest matching text,
//! and then the category in the bank's file.

use anyhow::Result;
use sqlx::{Sqlite, SqliteConnection, SqliteExecutor, SqlitePool};

use crate::{now, recurring};

#[derive(Clone, Debug, PartialEq, Eq, sqlx::FromRow)]
pub struct Category {
    pub id: i64,
    pub name: String,
    pub kind: String,
    pub look: String,
}

impl Category {
    pub fn is_income(&self) -> bool {
        self.kind == "income"
    }
}

pub async fn all(db: impl SqliteExecutor<'_>) -> sqlx::Result<Vec<Category>> {
    sqlx::query_as("SELECT id, name, kind, look FROM categories ORDER BY kind DESC, name")
        .fetch_all(db)
        .await
}

pub fn name_problem(name: &str) -> Option<&'static str> {
    if name.is_empty() {
        Some("Give the category a name.")
    } else if name.chars().count() > 40 {
        Some("Use 40 characters or fewer.")
    } else {
        None
    }
}

/// Returns false if there is a category with that name already.
pub async fn add(db: &SqlitePool, name: &str, income: bool) -> sqlx::Result<bool> {
    let added = sqlx::query(
        "INSERT INTO categories (name, kind, look, created_at) VALUES (?, ?, 'other', ?)
         ON CONFLICT DO NOTHING",
    )
    .bind(name)
    .bind(if income { "income" } else { "spending" })
    .bind(now())
    .execute(db)
    .await?;
    Ok(added.rows_affected() > 0)
}

/// Returns false if another category has that name already.
pub async fn rename(db: &SqlitePool, id: i64, name: &str) -> sqlx::Result<bool> {
    let taken: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM categories WHERE name = ? AND id <> ?)")
            .bind(name)
            .bind(id)
            .fetch_one(db)
            .await?;
    if !taken {
        sqlx::query("UPDATE categories SET name = ? WHERE id = ?")
            .bind(name)
            .bind(id)
            .execute(db)
            .await?;
    }
    Ok(!taken)
}

/// Deletes a category and its rules. Its transactions are then sorted by what is left.
pub async fn delete(db: &SqlitePool, id: i64) -> sqlx::Result<()> {
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query("UPDATE transactions SET category_by = NULL WHERE category_id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM categories WHERE id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sort(&mut tx, None).await?;
    tx.commit().await
}

#[derive(sqlx::FromRow)]
pub struct Rule {
    pub id: i64,
    pub text: String,
    pub category: String,
    pub look: String,
    /// How many transactions have their category because of this rule.
    pub used: i64,
}

/// The rule that applies to a transaction `t`, if any.
const BEST_RULE: &str = "(SELECT rules.id FROM rules
     WHERE instr(lower(t.description), lower(rules.text)) > 0
     ORDER BY length(rules.text) DESC, rules.id DESC LIMIT 1)";

pub async fn rules(db: &SqlitePool) -> sqlx::Result<Vec<Rule>> {
    let mut query = sqlx::QueryBuilder::<Sqlite>::new("WITH used AS (SELECT ");
    query.push(BEST_RULE);
    query.push(
        " AS rule, COUNT(*) AS n FROM transactions t WHERE t.category_by = 'rule'
             AND t.gone_at IS NULL GROUP BY 1)
         SELECT rules.id, text, name AS category, look, COALESCE(n, 0) AS used
         FROM rules JOIN categories ON categories.id = category_id
         LEFT JOIN used ON used.rule = rules.id
         ORDER BY text COLLATE NOCASE",
    );
    query.build_query_as().fetch_all(db).await
}

pub fn rule_problem(text: &str) -> Option<&'static str> {
    match text.chars().count() {
        0 => Some("Enter part of a payee’s name."),
        1 => Some("Use at least 2 characters, or it would match almost everything."),
        101.. => Some("Use 100 characters or fewer."),
        _ => None,
    }
}

/// Adds a rule, or changes the one with the same text, and applies it right away.
/// Returns false if there is no such category.
pub async fn add_rule(db: &SqlitePool, text: &str, category_id: i64) -> sqlx::Result<bool> {
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    if !exists(&mut tx, category_id).await? {
        return Ok(false);
    }
    put_rule(&mut tx, text, category_id).await?;
    sort(&mut tx, None).await?;
    // The category helps to tell bills from subscriptions.
    recurring::refresh(&mut tx).await?;
    tx.commit().await?;
    Ok(true)
}

/// Saves a rule without applying it.
pub async fn put_rule(db: &mut SqliteConnection, text: &str, category_id: i64) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO rules (text, category_id, created_at) VALUES (?, ?, ?)
         ON CONFLICT (text) DO UPDATE SET category_id = excluded.category_id",
    )
    .bind(text)
    .bind(category_id)
    .bind(now())
    .execute(db)
    .await?;
    Ok(())
}

pub async fn delete_rule(db: &SqlitePool, id: i64) -> sqlx::Result<()> {
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query("DELETE FROM rules WHERE id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sort(&mut tx, None).await?;
    tx.commit().await
}

pub async fn exists(db: &mut SqliteConnection, id: i64) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM categories WHERE id = ?)")
        .bind(id)
        .fetch_one(db)
        .await
}

/// Gives every transaction the category that the rules and files say, in one account or in all.
/// Leaves alone what a person chose.
pub async fn sort(db: &mut SqliteConnection, account_id: Option<i64>) -> sqlx::Result<()> {
    let mut query = sqlx::QueryBuilder::<Sqlite>::new("WITH best AS (SELECT t.id, ");
    query.push(BEST_RULE);
    query.push(" AS rule FROM transactions t WHERE t.category_by IS NOT 'person'");
    if let Some(id) = account_id {
        query.push(" AND t.account_id = ").push_bind(id);
    }
    query.push(
        "), chosen AS (
             SELECT best.id, COALESCE(rules.category_id, t.file_category_id) AS category,
                 CASE WHEN rules.id IS NOT NULL THEN 'rule'
                      WHEN t.file_category_id IS NOT NULL THEN 'file' END AS by
             FROM best JOIN transactions t ON t.id = best.id
             LEFT JOIN rules ON rules.id = best.rule)
         UPDATE transactions SET category_id = chosen.category, category_by = chosen.by
         FROM chosen WHERE chosen.id = transactions.id
             AND (category_id, category_by) IS NOT (chosen.category, chosen.by)",
    );
    query.build().execute(db).await?;
    Ok(())
}

/// The part of a payee that is likely to be the same next time: "CORNER MARKET" for
/// "CORNER MARKET 0231 SPRINGFIELD".
pub fn payee_stem(description: &str) -> String {
    let mut stem = String::new();
    for word in description.split_whitespace() {
        if word
            .chars()
            .any(|c| c.is_ascii_digit() || c == '#' || c == '*')
            && stem.len() >= 3
        {
            break;
        }
        if !stem.is_empty() {
            stem.push(' ');
        }
        stem.push_str(word);
    }
    stem.chars().take(100).collect()
}

/// Finds the category that a bank means. Banks have their own words for the usual ones.
pub fn from_bank<'a>(all: &'a [Category], words: &str) -> Option<&'a Category> {
    let words = words.trim().to_lowercase();
    if let Some(same) = all.iter().find(|c| c.name.to_lowercase() == words) {
        return Some(same);
    }
    let look = match words.as_str() {
        "grocery" | "supermarkets" | "food & groceries" => "groceries",
        "food & drink" | "food & dining" | "restaurants" | "restaurant" | "dining out"
        | "fast food" | "coffee shops" => "dining",
        "home" | "mortgage & rent" | "rent" | "mortgage" => "housing",
        "bills & utilities" | "bills" | "phone/cable" | "internet" | "mobile phone" => "utilities",
        "gas & fuel" | "gasoline" | "gas/automotive" | "fuel" => "gas",
        "auto & transport" | "public transportation" | "parking" | "taxi" => "transportation",
        "merchandise" | "clothing" | "department stores" | "electronics" => "shopping",
        "health & wellness" | "health & fitness" | "health care" | "medical" | "pharmacy"
        | "medical services" => "health",
        "travel/ entertainment" | "airfare" | "airlines" | "hotel" | "lodging" => "travel",
        "movies & dvds" | "music" | "arts" => "entertainment",
        "gifts & donations" | "charity" => "gifts",
        "childcare" | "education" => "kids",
        "paycheck" | "payroll" | "salary" | "interest income" => "income",
        _ => return None,
    };
    all.iter().find(|c| c.look == look)
}

/// Payees that have no category yet, with the most common first.
pub struct Unsorted {
    pub text: String,
    pub count: usize,
}

pub async fn unsorted(db: &SqlitePool) -> Result<Vec<Unsorted>> {
    let payees: Vec<(String, i64)> = sqlx::query_as(
        "SELECT description, COUNT(*) FROM transactions
         JOIN accounts ON accounts.id = account_id
         WHERE gone_at IS NULL AND category_id IS NULL AND category_by IS NULL AND is_transfer = 0 AND tracked = 1
             AND accounts.kind NOT IN ('loan', 'mortgage', 'property')
         GROUP BY description",
    )
    .fetch_all(db)
    .await?;
    let mut found: Vec<Unsorted> = Vec::new();
    let mut places = std::collections::HashMap::new();
    for (description, count) in payees {
        let text = payee_stem(&description);
        let place = *places.entry(text.to_lowercase()).or_insert_with(|| {
            found.push(Unsorted { text, count: 0 });
            found.len() - 1
        });
        found[place].count += count as usize;
    }
    found.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.text.cmp(&b.text)));
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_part_of_a_payee_that_repeats() {
        for (full, stem) in [
            ("CORNER MARKET 0231", "CORNER MARKET"),
            ("CORNER MARKET #12 SPRINGFIELD", "CORNER MARKET"),
            ("StreamBox", "StreamBox"),
            ("7 STAR DELI 44", "7 STAR DELI"),
            ("SQ *TEA HOUSE", "SQ *TEA HOUSE"),
            ("12345", "12345"),
        ] {
            assert_eq!(payee_stem(full), stem);
            assert!(full.contains(&payee_stem(full)), "a rule wouldn't match");
        }
    }

    #[test]
    fn understands_the_words_banks_use() {
        let category = |id, name: &str, look: &str| Category {
            id,
            name: name.into(),
            kind: "spending".into(),
            look: look.into(),
        };
        // Renamed by the household, and still found by its look.
        let all = [
            category(1, "Eating out", "dining"),
            category(2, "Merchandise", "other"),
        ];
        let id = |words| from_bank(&all, words).map(|c| c.id);
        assert_eq!(id("Food & Drink"), Some(1));
        assert_eq!(id("eating OUT "), Some(1));
        assert_eq!(id("Merchandise"), Some(2));
        assert_eq!(id("Unheard of"), None);
        assert_eq!(id("Gasoline"), None);
    }
}
