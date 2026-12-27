//! Months, as they are in addresses and reports.

use jiff::civil::Date;

/// The first day of a day's month.
pub fn first(day: Date) -> Date {
    day.first_of_month()
}

/// Reads "2026-12".
pub fn read(text: &str) -> Option<Date> {
    let is_short = text.len() == 7;
    is_short.then(|| format!("{text}-01").parse().ok())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    #[test]
    fn reads_only_months() {
        assert_eq!(read("2026-12"), Some(date(2026, 12, 1)));
        for bad in ["", "2026-13", "2026-1", "2026-12-01", "12-2026"] {
            assert_eq!(read(bad), None, "{bad}");
        }
    }
}
