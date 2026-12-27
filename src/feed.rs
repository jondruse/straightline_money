//! Bills as an iCalendar feed (RFC 5545), for calendar apps, and the secret links to it.

use std::fmt::Write;

use jiff::{Timestamp, ToSpan, civil::Date, tz::TimeZone};
use sqlx::SqlitePool;

use crate::{auth, now, recurring::Item};

/// How far the feed reaches back and ahead.
const PAST_DAYS: i64 = 60;
const AHEAD_MONTHS: i64 = 12;

pub async fn token(db: &SqlitePool, user: i64) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("SELECT token FROM calendar_feeds WHERE user_id = ?")
        .bind(user)
        .fetch_optional(db)
        .await
}

/// Makes a link for someone. Their old one stops working.
pub async fn renew(db: &SqlitePool, user: i64) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO calendar_feeds (user_id, token, created_at) VALUES (?, ?, ?)
         ON CONFLICT (user_id) DO UPDATE SET token = excluded.token,
             created_at = excluded.created_at",
    )
    .bind(user)
    .bind(auth::random_token())
    .bind(now())
    .execute(db)
    .await?;
    Ok(())
}

pub async fn turn_off(db: &SqlitePool, user: i64) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM calendar_feeds WHERE user_id = ?")
        .bind(user)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn is_known(db: &SqlitePool, token: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM calendar_feeds WHERE token = ?)")
        .bind(token)
        .fetch_one(db)
        .await
}

/// All-day events for what was charged lately and what is due in the next year.
pub fn write(items: &[Item], today: Date, moment: Timestamp) -> String {
    let stamp = moment
        .to_zoned_datetime(TimeZone::UTC)
        .strftime("%Y%m%dT%H%M%SZ");
    let mut text = String::new();
    let mut line = |words: &str| fold(&mut text, words);
    for words in [
        "BEGIN:VCALENDAR",
        "VERSION:2.0",
        "PRODID:-//Straightline//Bills//EN",
        "CALSCALE:GREGORIAN",
        "METHOD:PUBLISH",
        "NAME:Bills",
        "X-WR-CALNAME:Bills",
        "REFRESH-INTERVAL;VALUE=DURATION:PT12H",
        "X-PUBLISHED-TTL:PT12H",
    ] {
        line(words);
    }
    let mut event = |id: String, day: Date, title: String, item: &Item| {
        let from = item.account.as_ref().map(|a| format!("From {}. ", a.1));
        let about = format!("{}{}", from.unwrap_or_default(), item.every.label());
        line("BEGIN:VEVENT");
        line(&format!("UID:{id}@straightline"));
        line(&format!("DTSTAMP:{stamp}"));
        line(&format!("DTSTART;VALUE=DATE:{}", day.strftime("%Y%m%d")));
        let after = day.saturating_add(1.day());
        line(&format!("DTEND;VALUE=DATE:{}", after.strftime("%Y%m%d")));
        line(&format!("SUMMARY:{}", escape(&title)));
        line(&format!("DESCRIPTION:{}", escape(&about)));
        // Nobody is busy because a bill is due.
        line("TRANSP:TRANSPARENT");
        line("END:VEVENT");
    };
    let start = today.saturating_sub(PAST_DAYS.days());
    let end = today.saturating_add(AHEAD_MONTHS.months());
    for item in items {
        let id = item.id;
        for charge in item.charges_in(start, today) {
            let title = format!("{}, {} paid", item.name, item.money(charge.cents));
            event(format!("charge-{}", charge.id), charge.day, title, item);
        }
        let late = item.late(today).into_iter();
        for day in late.chain(item.due(today, end)) {
            let title = if item.trial_ends == Some(day) {
                format!(
                    "{} free trial ends, then {} {}",
                    item.name,
                    item.price(),
                    item.every.unit()
                )
            } else {
                format!("{}, {}", item.name, item.price())
            };
            event(format!("bill-{id}-{day}"), day, title, item);
        }
    }
    line("END:VCALENDAR");
    text
}

fn escape(text: &str) -> String {
    let mut safe = String::with_capacity(text.len());
    for letter in text.chars() {
        match letter {
            '\\' | ';' | ',' => {
                safe.push('\\');
                safe.push(letter);
            }
            '\n' => safe.push_str("\\n"),
            c if c.is_control() => {}
            c => safe.push(c),
        }
    }
    safe
}

/// Adds a line. Long ones continue after a space, because lines can have 75 bytes at most.
fn fold(text: &mut String, line: &str) {
    let mut width = 0;
    for letter in line.chars() {
        if width + letter.len_utf8() > 75 {
            text.push_str("\r\n ");
            width = 1;
        }
        let _ = text.write_char(letter);
        width += letter.len_utf8();
    }
    text.push_str("\r\n");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_safe_in_a_feed() {
        assert_eq!(
            escape("A, B; C\\D\r\nEND:VEVENT"),
            "A\\, B\\; C\\\\D\\nEND:VEVENT"
        );
    }

    #[test]
    fn long_lines_are_folded_between_letters() {
        let mut text = String::new();
        let line = format!("SUMMARY:{}", "é".repeat(80));
        fold(&mut text, &line);
        assert!(text.ends_with("\r\n"));
        assert!(text.split("\r\n").all(|l| l.len() <= 75));
        assert_eq!(text.replace("\r\n ", "").trim_end(), line);
    }
}
