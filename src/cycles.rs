//! Finds a rhythm in a list of charges. Nothing here knows about the database.

use jiff::{ToSpan, civil::Date};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Every {
    Week,
    TwoWeeks,
    Month,
    Quarter,
    Year,
}

impl Every {
    pub const ALL: [Self; 5] = [
        Self::Week,
        Self::TwoWeeks,
        Self::Month,
        Self::Quarter,
        Self::Year,
    ];

    /// The name used in the database and in forms.
    pub fn name(self) -> &'static str {
        match self {
            Self::Week => "week",
            Self::TwoWeeks => "two_weeks",
            Self::Month => "month",
            Self::Quarter => "quarter",
            Self::Year => "year",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.name() == name)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Week => "Weekly",
            Self::TwoWeeks => "Every two weeks",
            Self::Month => "Monthly",
            Self::Quarter => "Every three months",
            Self::Year => "Yearly",
        }
    }

    /// For after an amount.
    pub fn unit(self) -> &'static str {
        match self {
            Self::Week => "a week",
            Self::TwoWeeks => "every two weeks",
            Self::Month => "a month",
            Self::Quarter => "every three months",
            Self::Year => "a year",
        }
    }

    pub fn times_a_year(self) -> i64 {
        match self {
            Self::Week => 52,
            Self::TwoWeeks => 26,
            Self::Month => 12,
            Self::Quarter => 4,
            Self::Year => 1,
        }
    }

    fn days(self) -> i64 {
        match self {
            Self::Week => 7,
            Self::TwoWeeks => 14,
            Self::Month => 30,
            Self::Quarter => 91,
            Self::Year => 365,
        }
    }

    /// How many days off a regular charge can be. Weekends and short months do this.
    fn strict(self) -> i64 {
        match self {
            Self::Week | Self::TwoWeeks => 1,
            Self::Month => 4,
            Self::Quarter => 7,
            Self::Year => 14,
        }
    }

    /// How late a charge can be before it counts as missed. Also how far off one can be, once
    /// the rhythm is known.
    pub fn grace(self) -> i64 {
        match self {
            Self::Week => 3,
            Self::TwoWeeks => 4,
            Self::Month => 7,
            Self::Quarter => 12,
            Self::Year => 20,
        }
    }

    /// The day `times` cycles after a day. It counts from the first one, so that the 31st
    /// doesn't turn into the 28th for good.
    pub fn after(self, day: Date, times: i64) -> Date {
        day.saturating_add(match self {
            Self::Week => (7 * times).days(),
            Self::TwoWeeks => (14 * times).days(),
            Self::Month => times.months(),
            Self::Quarter => (3 * times).months(),
            Self::Year => times.years(),
        })
    }

    /// The first day in the cycle that is on or after `from`, counting from `last`.
    pub fn next(self, last: Date, from: Date) -> Date {
        let mut times = (days_between(last, from) / (self.days() + 1)).max(1);
        while self.after(last, times) < from && times < 10_000 {
            times += 1;
        }
        self.after(last, times)
    }
}

pub fn days_between(a: Date, b: Date) -> i64 {
    i64::from((b - a).get_days())
}

/// One charge. `cents` is what it cost, so it's positive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Charge {
    pub id: i64,
    pub day: Date,
    pub cents: i64,
    pub account_id: i64,
}

/// What a list of charges looks like.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rhythm {
    pub every: Every,
    /// Whether the amount is different almost every time.
    pub varies: bool,
    /// Regular enough to be a commitment, and not a habit.
    pub sure: bool,
}

/// Whether the amount stays the same, apart from a price change now and then.
pub fn is_steady(charges: &[Charge], every: Every) -> bool {
    let changes = charges.windows(2).filter(|w| w[0].cents != w[1].cents);
    let changes = changes.count();
    // A yearly price can change between the only two charges there are.
    let is_yearly_pair = every == Every::Year && charges.len() == 2 && spread(charges) <= 150;
    changes == 0 || is_yearly_pair || (changes * 3 <= charges.len() && spread(charges) <= 200)
}

/// The largest amount as a percentage of the smallest.
fn spread(charges: &[Charge]) -> i64 {
    let all = || charges.iter().map(|c| c.cents);
    let least = all().min().unwrap_or(1).max(1);
    all().max().unwrap_or(1).saturating_mul(100) / least
}

/// Finds the rhythm of charges that are sorted by day, if they have one.
pub fn detect(charges: &[Charge]) -> Option<Rhythm> {
    let mut gaps: Vec<i64> = charges
        .windows(2)
        .map(|w| days_between(w[0].day, w[1].day))
        .collect();
    let (count, spread) = (charges.len(), spread(charges));
    let fits = |gap: i64, every: Every, times: i64| {
        (gap - every.days() * times).abs() <= every.strict() * times
    };
    for every in Every::ALL {
        let off = gaps.iter().filter(|g| !fits(**g, every, 1));
        let off: Vec<i64> = off.copied().collect();
        // Among several, one can be missing.
        let is_regular = match off[..] {
            [] => !gaps.is_empty(),
            [gap] => count >= 5 && fits(gap, every, 2),
            _ => false,
        };
        if !is_regular {
            continue;
        }
        let varies = !is_steady(charges, every);
        let is_often = matches!(every, Every::Week | Every::TwoWeeks);
        let least = match (is_often, varies) {
            (true, true) => 4,
            (true, false) | (false, true) => 3,
            (false, false) => 2,
        };
        if count >= least && spread <= 300 {
            return Some(Rhythm {
                every,
                varies,
                sure: !(varies && is_often),
            });
        }
        return None;
    }
    // Not regular, but often enough to ask about.
    if count < 4 || spread > 175 {
        return None;
    }
    gaps.sort_unstable();
    let middle = gaps[gaps.len() / 2];
    let average = gaps.iter().sum::<i64>() / gaps.len() as i64;
    let (least, most) = (gaps[0], gaps[gaps.len() - 1]);
    [(Every::Week, 4, 11), (Every::Month, 18, 45)]
        .into_iter()
        .find(|(every, low, high)| {
            fits(middle, *every, 1) && fits(average, *every, 1) && least >= *low && most <= *high
        })
        .map(|(every, _, _)| Rhythm {
            every,
            varies: !is_steady(charges, every),
            sure: false,
        })
}

/// Picks the charges that belong to a known rhythm, and leaves out other purchases from the
/// same payee. The charges must be sorted by day. Returns their places in the list.
pub fn chain(charges: &[Charge], every: Every) -> Vec<usize> {
    let from = |start: usize| {
        let mut chain = vec![start];
        let mut last = start;
        loop {
            let fits: Vec<usize> = (last + 1..charges.len())
                .filter(|i| follows(&charges[last], &charges[*i], every))
                .collect();
            let Some(first) = fits.first().map(|i| charges[*i].day) else {
                return chain;
            };
            // Of several that fit, the one with the same amount is the real one.
            let mut near = fits
                .iter()
                .take_while(|i| days_between(first, charges[**i].day) <= every.grace());
            last = near
                .find(|i| charges[**i].cents == charges[last].cents)
                .copied()
                .unwrap_or(fits[0]);
            chain.push(last);
        }
    };
    let same = |chain: &[usize]| {
        let pairs = chain.windows(2);
        pairs
            .filter(|w| charges[w[0]].cents == charges[w[1]].cents)
            .count()
    };
    let mut best = Vec::new();
    // The first purchase may not be part of it, so this tries a few.
    for start in 0..charges.len().min(12) {
        let chain = from(start);
        if (chain.len(), same(&chain)) > (best.len(), same(&best)) {
            best = chain;
        }
    }
    best
}

fn follows(last: &Charge, next: &Charge, every: Every) -> bool {
    let gap = days_between(last.day, next.day);
    let (days, grace) = (every.days(), every.grace());
    // After a long pause it can start again on any day.
    gap >= 3 * days - grace
        || (1..=2).any(|times| (gap - times * days).abs() <= grace)
        || (next.cents == last.cents && gap * 4 >= days * 3)
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    /// Charges some days after January 1, 2026.
    fn charges(all: &[(i64, i64)]) -> Vec<Charge> {
        let start = date(2026, 1, 1);
        let make = |(id, (day, cents)): (usize, &(i64, i64))| Charge {
            id: id as i64,
            day: start.saturating_add(day.days()),
            cents: *cents,
            account_id: 1,
        };
        all.iter().enumerate().map(make).collect()
    }

    fn found(all: &[(i64, i64)]) -> Option<(Every, bool, bool)> {
        detect(&charges(all)).map(|r| (r.every, r.varies, r.sure))
    }

    #[test]
    fn finds_each_rhythm() {
        use Every::*;
        let steady = |every| Some((every, false, true));
        assert_eq!(found(&[(0, 400), (7, 400), (14, 400)]), steady(Week));
        assert_eq!(found(&[(0, 9), (14, 9), (29, 9)]), steady(TwoWeeks));
        assert_eq!(found(&[(0, 999), (31, 999)]), steady(Month));
        assert_eq!(found(&[(0, 999), (90, 999), (181, 999)]), steady(Quarter));
        assert_eq!(found(&[(0, 9900), (367, 10900)]), steady(Year));
        // A price change, a missing month, and a bill that is different every time.
        assert_eq!(found(&[(0, 1599), (30, 1599), (61, 1799)]), steady(Month));
        let gap = [(0, 5), (31, 5), (61, 5), (120, 5), (151, 5)];
        assert_eq!(found(&gap), steady(Month));
        let electric = [(0, 14200), (30, 9800), (59, 17100)];
        assert_eq!(found(&electric), Some((Month, true, true)));
    }

    #[test]
    fn asks_about_habits_and_ignores_the_rest() {
        let coffee = [(0, 525), (6, 610), (15, 480), (21, 725), (28, 650)];
        assert_eq!(found(&coffee), Some((Every::Week, true, false)));
        for other in [
            &[(0, 500)][..],
            &[(0, 500), (0, 500)],
            &[(0, 2000), (30, 4100)],
            &[(0, 700), (3, 700), (40, 700)],
            &[(0, 100), (7, 900), (14, 100), (21, 1500)],
            &[],
        ] {
            assert_eq!(found(other), None, "{other:?}");
        }
    }

    #[test]
    fn leaves_other_purchases_out_of_a_chain() {
        let all = charges(&[
            (3, 80),
            (10, 999),
            (40, 999),
            (52, 4500),
            (70, 1199),
            (72, 999),
        ]);
        assert_eq!(chain(&all, Every::Month), [1, 2, 5]);
        // A new billing day, and a new start much later.
        let moved = charges(&[(0, 9), (30, 9), (75, 9), (105, 9), (290, 12)]);
        assert_eq!(chain(&moved, Every::Month), [0, 1, 2, 3, 4]);
    }

    #[test]
    fn counts_months_from_the_first_one() {
        let last = date(2026, 1, 31);
        assert_eq!(Every::Month.after(last, 1), date(2026, 2, 28));
        assert_eq!(Every::Month.after(last, 2), date(2026, 3, 31));
        assert_eq!(Every::Month.next(last, date(2026, 3, 1)), date(2026, 3, 31));
        assert_eq!(Every::Week.next(last, date(2026, 2, 14)), date(2026, 2, 14));
        assert_eq!(Every::Year.next(last, date(2026, 2, 1)), date(2027, 1, 31));
    }
}
