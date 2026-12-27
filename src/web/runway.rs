//! The chart at the top of the plan: what the checking accounts hold on each day of a pay
//! period, and what takes money out of them. The template only draws it.

use jiff::{ToSpan, civil::Date};

use crate::{
    accounts,
    money::Money,
    plan::{Allocated, Period},
    ui,
};

/// How tall the drawing is. Each day is 100 wide, and stretches with the page.
const HEIGHT: f64 = 300.0;
/// The room that two lines of words need.
const WORDS: f64 = 46.0;
/// How many icons fit below one day.
const ICONS: usize = 3;

/// What a payment is for, with the name of its color in the styles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pile {
    Bills,
    Debt,
    Save,
}

impl Pile {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Bills => "bills",
            Self::Debt => "debt",
            Self::Save => "save",
        }
    }
}

struct Out {
    day: Date,
    minor: i64,
    name: String,
    look: String,
    pile: Pile,
}

impl Out {
    fn of(a: &Allocated, pile: Pile) -> Self {
        Self {
            day: a.day,
            minor: a.minor,
            name: a.name.clone(),
            look: a.look.clone(),
            pile,
        }
    }
}

pub struct Day {
    /// "Today", "Tue 29", or "Jan 1" on the first day of a month.
    pub label: String,
    pub is_today: bool,
    pub out: Option<Going>,
}

/// What goes out on one day.
pub struct Going {
    pub sum: String,
    /// The largest first.
    pub icons: Vec<Mark>,
    /// How many have no room for an icon, and their words.
    pub more: Option<(usize, String)>,
    /// All the words, for people who can't see the icons.
    pub words: String,
}

/// One payment, as an icon in the color of its group.
pub struct Mark {
    pub look: String,
    pub pile: Pile,
    /// Its name and amount.
    pub words: String,
}

/// Words in the drawing.
pub struct Tag {
    /// From the left, in percent, and a few pixels more.
    pub x: String,
    pub dx: i32,
    pub y: String,
    pub anchor: &'static str,
    pub title: Option<String>,
    pub words: Option<String>,
    /// The name of its style, if it has its own.
    pub class: &'static str,
}

/// The lines, as paths.
pub struct Lines {
    pub width: usize,
    pub past: String,
    pub past_area: String,
    pub next: String,
    pub next_area: String,
    /// How far down the money is that the plan leaves alone.
    pub floor: Option<String>,
    pub tags: Vec<Tag>,
}

pub struct Runway {
    pub days: Vec<Day>,
    /// Nothing if the balances aren't known.
    pub lines: Option<Lines>,
}

/// What still goes out, on the day when it's due or on the last day.
fn open(now: &Period) -> Vec<Out> {
    let mut all: Vec<Out> = Vec::new();
    let is_open = |a: &&Allocated| !a.is_paid();
    let bills = now.allocated.iter().filter(is_open);
    all.extend(bills.map(|a| Out::of(a, Pile::Bills)));
    for card in &now.cards {
        all.push(Out {
            day: card.next_due().unwrap_or(now.end),
            minor: card.to_send(),
            name: card.name.clone(),
            look: "card".into(),
            pile: Pile::Debt,
        });
    }
    for loan in &now.loans {
        let look = accounts::look(loan.kind, &loan.name);
        let payments = loan.payments.iter().filter(is_open);
        let regular = payments
            .clone()
            .fold(0_i64, |s, a| s.saturating_add(a.minor));
        all.extend(payments.map(|a| Out {
            name: loan.name.clone(),
            look: look.into(),
            ..Out::of(a, Pile::Debt)
        }));
        all.push(Out {
            day: loan.next_due().unwrap_or(now.end),
            minor: loan.to_send().saturating_sub(regular),
            name: loan.name.clone(),
            look: look.into(),
            pile: Pile::Debt,
        });
    }
    let mut rest = now.to_save();
    for fund in &now.funds {
        for a in fund.moves.iter().filter(is_open) {
            rest = rest.saturating_sub(a.minor);
            all.push(Out {
                name: fund.goal.name.clone(),
                look: "goal".into(),
                ..Out::of(a, Pile::Save)
            });
        }
    }
    for a in now.savings.iter().filter(is_open) {
        rest = rest.saturating_sub(a.minor);
        all.push(Out::of(a, Pile::Save));
    }
    let waiting = now.funds.iter().filter(|f| !f.is_covered);
    let mut waiting = waiting.filter(|f| f.planned() > f.moved().max(0));
    let (name, look) = match (waiting.next(), waiting.next()) {
        (Some(only), None) => (only.goal.name.clone(), "goal"),
        _ => ("Savings".into(), "shield"),
    };
    // Without this, the line would not end at what the plan says is left.
    all.push(Out {
        day: now.end,
        minor: rest,
        name,
        look: look.into(),
        pile: Pile::Save,
    });
    all.retain(|out| out.minor != 0);
    all
}

/// What went out in a period that is over.
fn paid(now: &Period) -> Vec<Out> {
    let bills = now.allocated.iter().map(|a| Out::of(a, Pile::Bills));
    let loans = now.loans.iter().flat_map(|loan| {
        loan.payments.iter().map(|a| Out {
            name: loan.name.clone(),
            look: accounts::look(loan.kind, &loan.name).into(),
            ..Out::of(a, Pile::Debt)
        })
    });
    let funds = now.funds.iter().flat_map(|fund| {
        fund.moves.iter().map(|a| Out {
            name: fund.goal.name.clone(),
            look: "goal".into(),
            ..Out::of(a, Pile::Save)
        })
    });
    let savings = now.savings.iter().map(|a| Out::of(a, Pile::Save));
    bills.chain(loans).chain(funds).chain(savings).collect()
}

fn day_of(now: &Period, day: Date, today: Date, outs: &[Out]) -> Day {
    // What is late can go out today.
    let mine = outs.iter().filter(|out| {
        if day == today {
            out.day <= day
        } else {
            out.day == day
        }
    });
    let label = if day == today {
        "Today".into()
    } else if day.day() == 1 {
        day.strftime("%b %-d").to_string()
    } else {
        day.strftime("%a %-d").to_string()
    };
    Day {
        label,
        is_today: day == today,
        out: going(now, mine),
    }
}

fn going<'a>(now: &Period, outs: impl Iterator<Item = &'a Out>) -> Option<Going> {
    // A loan with an additional payment is one thing, with one icon.
    let mut mine: Vec<(&Out, i64)> = Vec::new();
    for out in outs {
        match mine
            .iter_mut()
            .find(|(o, _)| o.name == out.name && o.pile == out.pile)
        {
            Some((_, sum)) => *sum = sum.saturating_add(out.minor),
            None => mine.push((out, out.minor)),
        }
    }
    if mine.is_empty() {
        return None;
    }
    mine.sort_by_key(|(_, minor)| minor.saturating_neg());
    let sum = mine.iter().fold(0_i64, |s, (_, m)| s.saturating_add(*m));
    let mut icons: Vec<Mark> = mine
        .iter()
        .map(|(out, minor)| Mark {
            look: out.look.clone(),
            pile: out.pile,
            words: format!("{}, {}", out.name, now.money(*minor)),
        })
        .collect();
    let join = |marks: &[Mark]| {
        let words: Vec<&str> = marks.iter().map(|mark| mark.words.as_str()).collect();
        words.join("; ")
    };
    let words = join(&icons);
    let more = (icons.len() > ICONS).then(|| {
        let rest = icons.split_off(ICONS - 1);
        (rest.len(), join(&rest))
    });
    Some(Going {
        sum: ui::whole(now.money(sum)),
        icons,
        more,
        words,
    })
}

/// A line with a step for each day, from the day with this number on.
fn steps(from: usize, heights: &[f64]) -> String {
    let mut path = String::new();
    for (n, y) in heights.iter().enumerate() {
        path += &match n {
            0 => format!("M{} {y:.1}", from * 100),
            _ => format!("V{y:.1}"),
        };
        path += &format!("H{}", (from + n + 1) * 100);
    }
    path
}

fn percent(day: usize, days: usize) -> String {
    format!("{:.2}%", day as f64 * 100.0 / days as f64)
}

impl Runway {
    pub fn new(now: &Period, today: Date, is_now: bool) -> Self {
        let outs = if is_now { open(now) } else { paid(now) };
        let dates: Vec<Date> = now
            .start
            .series(1.day())
            .take_while(|day| *day <= now.end)
            .collect();
        let days = dates.iter().map(|day| day_of(now, *day, today, &outs));
        Self {
            days: days.collect(),
            lines: lines(now, today, is_now, &dates, &outs),
        }
    }
}

fn lines(now: &Period, today: Date, is_now: bool, dates: &[Date], outs: &[Out]) -> Option<Lines> {
    let past = &now.balances;
    let held = *past.last()?;
    let count = dates.len();
    // What is left at the end of each day after today.
    let mut left = held;
    let mut after = Vec::new();
    if is_now {
        for day in &dates[past.len()..] {
            let is_first = after.is_empty();
            let gone = outs
                .iter()
                .filter(|out| out.day == *day || (is_first && out.day <= today));
            left = gone.fold(left, |left, out| left.saturating_sub(out.minor));
            after.push(left);
        }
        // On the last day, nothing comes after today.
        if after.is_empty() {
            left = now.cash_left().unwrap_or(left);
        }
    }
    let floor = is_now
        .then(|| left.saturating_sub(now.left()))
        .filter(|minor| *minor > 0);
    let all = || past.iter().chain(&after).chain([&left]);
    let bottom = all().copied().min().unwrap_or(0).min(0) as f64;
    let top = (all().copied().max().unwrap_or(0) as f64 * 1.03).max(bottom + 1.0);
    let y = |minor: i64| (top - minor as f64) / (top - bottom) * HEIGHT;
    let heights = |minors: &[i64]| minors.iter().map(|m| y(*m)).collect::<Vec<f64>>();

    let split = past.len();
    let (start, end) = (y(held), y(left));
    let past_line = steps(0, &heights(past));
    let mut next = format!("M{} {start:.1}", split * 100);
    let after_line = steps(split, &heights(&after));
    // The line goes on from today, so its first step is down and not a new start.
    match after_line.split_once(' ') {
        Some((_, rest)) => next += &format!("V{rest}"),
        None => next += &format!("V{end:.1}"),
    }
    let base = floor.map_or(y(0).min(HEIGHT), y);

    let mut tags = Vec::new();
    if is_now {
        let is_early = split < 3;
        // Balances from before today are usually higher, so there is room below the line.
        let is_low = start + WORDS + 30.0 > base;
        tags.push(Tag {
            x: percent(if is_early { split - 1 } else { split }, count),
            dx: if is_early { 8 } else { -12 },
            y: format!(
                "{:.0}",
                if is_low { start - 28.0 } else { start + 24.0 }.max(16.0)
            ),
            anchor: if is_early { "start" } else { "end" },
            title: Some(now.money(held).to_string()),
            words: Some(
                if now.is_checking {
                    "in checking today"
                } else {
                    "in your accounts today"
                }
                .into(),
            ),
            class: "",
        });
    }
    tags.extend(largest_step(
        now,
        &dates[split..],
        held,
        &after,
        outs,
        today,
        &y,
        split,
        count,
    ));
    if let Some(floor) = floor {
        let kept = if now.held_before == Some(floor) {
            let since = if now.by_pay { "payday" } else { "this month" };
            format!("{} from before {since}, left alone", now.money(floor))
        } else {
            format!("{} left alone", now.money(floor))
        };
        let at = y(floor);
        let below = at < HEIGHT - 22.0;
        // A narrow page starts at today, so there the words go next to it. That's only free
        // below the line, and needs three days.
        let has_room = below && split + 3 <= count;
        let places: &[(usize, i32, &str)] = if has_room {
            &[(0, 0, "if-wide"), (split, 12, "if-narrow")]
        } else {
            &[(0, 0, "")]
        };
        tags.extend(places.iter().map(|(day, dx, class)| Tag {
            x: percent(*day, count),
            dx: *dx,
            y: format!("{:.0}", if below { at + 18.0 } else { at - 9.0 }),
            anchor: "start",
            title: None,
            words: Some(kept.clone()),
            class,
        }));
    }
    let answer: Money = now.money(if is_now { now.left() } else { left });
    tags.push(Tag {
        x: "100%".into(),
        dx: 0,
        y: format!("{:.0}", if end > 26.0 { end - 10.0 } else { end + 24.0 }),
        anchor: "end",
        title: Some(if is_now {
            format!("{answer} left")
        } else {
            answer.to_string()
        }),
        words: None,
        class: "is-answer",
    });
    Some(Lines {
        width: count * 100,
        past_area: format!("{past_line}V{HEIGHT}H0Z"),
        past: past_line,
        next_area: format!("{next}V{base:.1}H{}Z", split * 100),
        next,
        floor: floor.map(|minor| format!("{:.1}", y(minor))),
        tags,
    })
}

/// Words for the day that takes the most, if there is room for them.
#[allow(clippy::too_many_arguments)]
fn largest_step(
    now: &Period,
    dates: &[Date],
    held: i64,
    after: &[i64],
    outs: &[Out],
    today: Date,
    y: &dyn Fn(i64) -> f64,
    split: usize,
    count: usize,
) -> Option<Tag> {
    let before = |n: usize| if n == 0 { held } else { after[n - 1] };
    let place = (0..after.len()).max_by_key(|n| before(*n).saturating_sub(after[*n]))?;
    let (high, low) = (y(before(place)), y(after[place]));
    // Three days wide, and not in the way of the words at the end.
    if low - high < WORDS + 34.0 || split + place + 3 > count {
        return None;
    }
    let day = dates[place];
    let is_mine = |out: &&Out| out.day == day || (place == 0 && out.day <= today);
    let mut mine: Vec<&Out> = outs.iter().filter(is_mine).collect();
    mine.sort_by_key(|out| out.minor.saturating_neg());
    let title = match mine.as_slice() {
        [] => return None,
        [one] => one.name.clone(),
        [one, other] => format!("{} and {}", one.name, other.name),
        [one, rest @ ..] => format!("{} and {} more", one.name, rest.len()),
    };
    let sum = before(place).saturating_sub(after[place]);
    let on = if place == 0 && day == today {
        "today".into()
    } else {
        day.strftime("on %b %-d").to_string()
    };
    Some(Tag {
        x: percent(split + place, count),
        dx: 14,
        y: format!("{:.0}", high + 28.0),
        anchor: "start",
        title: Some(title),
        words: Some(format!("{} {on}", now.money(sum))),
        class: "",
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use jiff::civil::date;

    use super::*;
    use crate::{config::Config, db, demo, plan::Plan};

    #[tokio::test]
    async fn the_line_ends_at_what_the_plan_has_left() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config {
            data_dir: dir.path().join("data"),
            key_file: dir.path().join("key"),
            bind: "127.0.0.1".into(),
            port: 0,
            public_url: None,
        };
        let pool = db::open(&config).await.unwrap();
        let today = date(2026, 12, 26);
        demo::fill(&pool, today).await.unwrap();
        let plan = Plan::load(&pool, today).await.unwrap();
        let now = plan.now();
        let out = open(&now).iter().map(|out| out.minor).sum::<i64>();
        assert_eq!(now.held.map(|held| held - out), now.cash_left());
        assert_eq!(now.balances.last().copied(), now.held);

        let runway = Runway::new(&now, today, true);
        assert_eq!(runway.days.iter().filter(|day| day.is_today).count(), 1);

        // Each payment has its own icon, or is in the number after them.
        let mut shown = 0;
        for going in runway.days.iter().filter_map(|day| day.out.as_ref()) {
            let more = going.more.as_ref().map_or(0, |more| more.0);
            assert!(going.icons.len() + usize::from(more > 0) <= ICONS);
            assert_ne!(more, 1);
            shown += going.icons.len() + more;
        }
        let names: HashSet<(Date, String)> = open(&now)
            .into_iter()
            .map(|out| (out.day.max(today), out.name))
            .collect();
        assert_eq!(shown, names.len());
        let first = |name: &str| {
            let all = runway.days.iter().filter_map(|day| day.out.as_ref());
            let mut marks = all.flat_map(|going| &going.icons);
            marks.find(|m| m.words.starts_with(name)).map(|m| &*m.look)
        };
        assert_eq!(first("Home Loan"), Some("home"));
        assert_eq!(first("Car Loan"), Some("car"));
        let lines = runway.lines.unwrap();
        assert_eq!(lines.width, runway.days.len() * 100);
        let answer = lines.tags.iter().find(|tag| tag.class == "is-answer");
        let words = format!("{} left", now.money(now.left()));
        assert_eq!(answer.unwrap().title.as_deref(), Some(words.as_str()));

        // Two payments for one loan have one icon. What has no room is a number.
        let out = |name: &str, minor| Out {
            day: today,
            minor,
            name: name.into(),
            look: "repeat".into(),
            pile: Pile::Bills,
        };
        let four = [out("A", 100), out("B", 300), out("C", 200), out("D", 400)];
        let again = [out("A", 500)];
        let day = going(&now, four.iter().chain(&again)).unwrap();
        assert_eq!(day.icons.len(), 2);
        assert_eq!(day.icons[0].words, "A, $6.00");
        assert_eq!(day.more, Some((2, "B, $3.00; C, $2.00".into())));

        // An earlier one is over, so nothing comes after it.
        let (earlier, ..) = plan.from(plan.from(None).1.map(|before| before.0));
        let runway = Runway::new(&earlier, today, false);
        assert!(runway.days.iter().all(|day| !day.is_today));
        assert!(runway.lines.unwrap().floor.is_none());

        // Without a balance there are still days, but no line.
        let mut unknown = now;
        unknown.balances.clear();
        assert!(Runway::new(&unknown, today, true).lines.is_none());
    }
}
