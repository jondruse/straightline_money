//! Works out where the lines and marks of a chart go. The templates only draw them.

use crate::{
    money::{Currency, Money},
    ui,
};

/// More than anyone has, and small enough to draw.
const MOST: i64 = 1_000_000_000_000_000;

/// A line, drawn from 0 to 1000 across and 0 to 200 down.
pub struct Plot {
    pub line: String,
    /// Down to zero, for charts that start there.
    pub area: Option<String>,
    /// A second line to compare with.
    pub other: Option<String>,
    /// Where the lines behind it are, in percent, and their amounts.
    pub ticks: Vec<(String, String)>,
    /// Where the mark is, in percent.
    pub dot: (String, String),
    /// Each point's words, amount and height, for the script that shows them.
    pub points: String,
    /// How many points fit across.
    pub slots: usize,
}

/// The amounts that a chart's bottom and top stand for, and the step between its lines.
struct Scale {
    bottom: i64,
    top: i64,
    step: i64,
}

impl Scale {
    fn new(low: i64, high: i64, unit: i64) -> Self {
        let (low, high) = (low.clamp(-MOST, MOST), high.clamp(-MOST, MOST));
        let step = step(high - low, unit);
        let bottom = low.div_euclid(step) * step;
        // Room for whole steps, so that the lines mean something.
        let top = (high + step - 1).div_euclid(step) * step;
        let top = if top == bottom { bottom + step } else { top };
        Self { bottom, top, step }
    }

    /// How far down an amount is, from 0 to 1. Only for drawing, so rounding is fine.
    fn down(&self, minor: i64) -> f64 {
        let minor = minor.clamp(self.bottom, self.top);
        (self.top - minor) as f64 / (self.top - self.bottom) as f64
    }

    fn ticks(&self, currency: Currency) -> Vec<(String, String)> {
        (0..=(self.top - self.bottom) / self.step)
            .map(|n| {
                let minor = self.bottom + n * self.step;
                let words = ui::whole(Money::new(minor, currency));
                (percent(self.down(minor)), words)
            })
            .collect()
    }
}

/// A round amount that divides a range into a few parts.
fn step(range: i64, unit: i64) -> i64 {
    let mut step = unit;
    loop {
        for times in [1, 2, 5] {
            let step = step.saturating_mul(times);
            if step.saturating_mul(4) >= range {
                return step;
            }
        }
        step = step.saturating_mul(10);
    }
}

fn percent(part: f64) -> String {
    format!("{:.2}%", part * 100.0)
}

fn unit(currency: Currency) -> i64 {
    10_i64.pow(currency.decimals())
}

/// Draws a line through amounts, each with words for its day. `marked` gets the mark.
/// `other` is a line to compare with, which may go on for longer.
pub fn plot(
    currency: Currency,
    points: &[(String, i64)],
    other: &[i64],
    marked: usize,
    from_zero: bool,
) -> Plot {
    let all = points.iter().map(|p| p.1).chain(other.iter().copied());
    let zero = from_zero.then_some(0);
    let low = all.clone().chain(zero).min().unwrap_or(0);
    let high = all.chain(zero).max().unwrap_or(0);
    let scale = Scale::new(low, high, unit(currency));
    let slots = points.len().max(other.len()).max(2);
    let x = |n: usize| n as f64 / (slots - 1) as f64;
    let draw = |minors: &mut dyn Iterator<Item = i64>| {
        let mut path = String::new();
        for (n, minor) in minors.enumerate() {
            let letter = if n == 0 { 'M' } else { 'L' };
            let (x, y) = (x(n) * 1000.0, scale.down(minor) * 200.0);
            path += &format!("{letter}{x:.1} {y:.1}");
        }
        path
    };
    let line = draw(&mut points.iter().map(|p| p.1));
    let area = from_zero.then(|| {
        let (end, zero) = (x(points.len().max(1) - 1) * 1000.0, scale.down(0) * 200.0);
        format!("{line}L{end:.1} {zero:.1}L0 {zero:.1}Z")
    });
    let height = |minor: i64| percent(scale.down(minor));
    let words = points.iter().map(|(words, minor)| {
        let amount = ui::whole(Money::new(*minor, currency));
        format!("{words}|{amount}|{}", height(*minor))
    });
    Plot {
        other: (!other.is_empty()).then(|| draw(&mut other.iter().copied())),
        area,
        ticks: scale.ticks(currency),
        dot: (
            percent(x(marked)),
            height(points.get(marked).map_or(0, |p| p.1)),
        ),
        points: words.collect::<Vec<_>>().join(";"),
        slots,
        line,
    }
}

/// Columns that stand on zero, all in percent.
pub struct Bars {
    pub ticks: Vec<(String, String)>,
    /// The middle of each one, and its top.
    pub bars: Vec<(String, String)>,
}

pub fn bars(currency: Currency, amounts: &[i64]) -> Bars {
    let high = amounts.iter().copied().max().unwrap_or(0).max(0);
    let scale = Scale::new(0, high, unit(currency));
    let slots = amounts.len().max(1) as f64;
    let place = |(n, minor): (usize, &i64)| {
        let middle = (n as f64 + 0.5) / slots;
        (percent(middle), percent(scale.down(*minor)))
    };
    Bars {
        ticks: scale.ticks(currency),
        bars: amounts.iter().enumerate().map(place).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_are_round_amounts() {
        assert_eq!(step(648_022, 100), 200_000);
        assert_eq!(step(40_000, 100), 10_000);
        assert_eq!(step(0, 100), 100);
        assert_eq!(step(2 * MOST, 100), MOST / 2);
    }

    #[test]
    fn draws_any_amounts() {
        let point = |minor| (String::from("Today"), minor);
        for all in [
            vec![],
            vec![point(0)],
            vec![point(i64::MIN), point(i64::MAX)],
            vec![point(-5), point(-5)],
        ] {
            for from_zero in [true, false] {
                let plot = plot(Currency::USD, &all, &[], 0, from_zero);
                assert!((2..=7).contains(&plot.ticks.len()), "{:?}", plot.ticks);
                assert!(!plot.line.contains("NaN") && !plot.line.contains("inf"));
            }
        }
        let drawn = plot(
            Currency::USD,
            &[point(0), point(40_000)],
            &[1, 2, 3],
            1,
            true,
        );
        assert_eq!(drawn.line, "M0.0 200.0L500.0 0.0");
        assert_eq!((drawn.slots, drawn.dot.0.as_str()), (3, "50.00%"));
        assert_eq!(bars(Currency::USD, &[-100, 40_000]).bars[1].1, "0.00%");
        assert_eq!(bars(Currency::USD, &[-100, 40_000]).bars[0].1, "100.00%");
    }
}
