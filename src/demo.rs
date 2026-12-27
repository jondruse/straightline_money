//! A made-up household with 90 days of history, the same one the designs show.
//! Every name, place and amount here is invented.

use std::collections::BTreeMap;

use anyhow::{Result, ensure};
use jiff::{ToSpan, civil::Date};
use sqlx::SqlitePool;

use crate::{
    accounts::{self, Kind, NewAccount},
    categories, goals,
    import::{self, Incoming, Source, Statement},
    money::{Currency, Money},
    plan::{self, CardPlan},
};

const PROVIDER: &str = "demo";
const SOURCE: Source = Source {
    name: PROVIDER,
    updates: true,
};
const DAYS: i64 = 90;

/// Name, bank, kind, and today's balance in cents.
const ACCOUNTS: [(&str, Option<&str>, Kind, i64); 8] = [
    (
        "Everyday Checking",
        Some("First Prairie Bank"),
        Kind::Checking,
        648_022,
    ),
    (
        "Emergency Savings",
        Some("First Prairie Bank"),
        Kind::Savings,
        1_120_000,
    ),
    (
        "Joint Savings",
        Some("Lakeshore Credit Union"),
        Kind::Savings,
        308_000,
    ),
    (
        "Cash Back Card",
        Some("Northline Card"),
        Kind::CreditCard,
        -128_460,
    ),
    (
        "Travel Card",
        Some("Northline Card"),
        Kind::CreditCard,
        -15_562,
    ),
    (
        "Home Loan",
        Some("Lakeshore Credit Union"),
        Kind::Mortgage,
        -22_500_000,
    ),
    ("House", None, Kind::Property, 39_000_000),
    (
        "Car Loan",
        Some("Lakeshore Credit Union"),
        Kind::Loan,
        -1_184_000,
    ),
];
const CHECKING: usize = 0;
const EMERGENCY: usize = 1;
const JOINT: usize = 2;
const CASH_BACK: usize = 3;
const TRAVEL: usize = 4;
const LOAN: usize = 5;
const HOUSE: usize = 6;
const CAR: usize = 7;

/// What the household has taught it so far. The books and the hardware store are still open.
const RULES: [(&str, &str); 27] = [
    ("Corner Market", "groceries"),
    ("Green Basket", "groceries"),
    ("Corner Coffee", "dining"),
    ("Noodle House", "dining"),
    ("Oak Street Bakery", "dining"),
    ("Taqueria Luna", "dining"),
    ("Fuel Stop", "gas"),
    ("City Transit", "transportation"),
    ("Harbor Pharmacy", "health"),
    ("Homeroom Goods", "shopping"),
    ("Skylark Air", "travel"),
    ("Pine Lodge", "travel"),
    ("Ironworks Gym", "subscriptions"),
    ("StreamBox", "subscriptions"),
    ("Tunewave", "subscriptions"),
    ("PlayPort", "subscriptions"),
    ("Cloud Locker", "subscriptions"),
    ("News Daily", "subscriptions"),
    ("Electric", "utilities"),
    ("Internet", "utilities"),
    ("City Water", "utilities"),
    ("Home Loan Payment", "housing"),
    ("Car Loan Payment", "transportation"),
    ("Little Oaks Childcare", "kids"),
    ("Prairie Mutual Insurance", "insurance"),
    ("Paycheck", "income"),
    ("Interest", "income"),
];

struct Entry {
    account: usize,
    day: Date,
    cents: i64,
    description: &'static str,
    pending: bool,
}

/// Fills a database that has no accounts yet. Returns how many transactions it added.
pub async fn fill(db: &SqlitePool, today: Date) -> Result<usize> {
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    let taken: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM accounts)")
        .fetch_one(&mut *tx)
        .await?;
    ensure!(
        !taken,
        "this database already has accounts, so the demo data was not added"
    );

    let known = categories::all(&mut *tx).await?;
    for (text, look) in RULES {
        // Someone may have deleted a category before trying the demo.
        if let Some(category) = known.iter().find(|c| c.look == look) {
            categories::put_rule(&mut tx, text, category.id).await?;
        }
    }

    let entries = entries(today)?;
    let mut added = 0;
    for (index, (name, institution, kind, balance)) in ACCOUNTS.into_iter().enumerate() {
        let provider_id = format!("demo-account-{index}");
        let id = accounts::add(
            &mut tx,
            &NewAccount {
                name,
                institution,
                kind,
                currency: Currency::USD,
                provider: institution.map(|_| (PROVIDER, provider_id.as_str())),
            },
        )
        .await?;

        let mine: Vec<&Entry> = entries.iter().filter(|e| e.account == index).collect();
        let transactions: Vec<Incoming> = mine
            .iter()
            .enumerate()
            .map(|(n, e)| Incoming {
                provider_id: format!("demo-{index}-{n}"),
                day: e.day,
                amount: Money::usd(e.cents),
                description: e.description.to_owned(),
                pending: e.pending,
                category: None,
                raw: format!(
                    "{{\"id\":\"demo-{index}-{n}\",\"day\":\"{}\",\"cents\":{},\"description\":\"{}\"}}",
                    e.day, e.cents, e.description
                ),
            })
            .collect();
        let statement = Statement {
            source: SOURCE,
            transactions,
            balance: None,
            complete_since: None,
        };
        added += import::import_in(&mut tx, id, &statement).await?.added;

        // Walk back from today's balance, so the history always agrees with the transactions.
        let mut by_day: BTreeMap<Date, i64> = BTreeMap::new();
        for entry in &mine {
            *by_day.entry(entry.day).or_default() += entry.cents;
        }
        let mut cents = balance;
        for back in 0..=DAYS {
            let day = today.checked_sub(back.days())?;
            accounts::set_balance(&mut tx, id, day, Money::usd(cents)).await?;
            cents -= by_day.get(&day).copied().unwrap_or(0);
        }
    }
    tx.commit().await?;

    let goals = [
        ("Emergency fund", 1_500_000, None, EMERGENCY),
        (
            "Trip to the coast",
            500_000,
            Some(today.checked_add(6.months())?),
            JOINT,
        ),
    ];
    for (name, cents, by_day, account) in goals {
        let account_id = sqlx::query_scalar("SELECT id FROM accounts WHERE provider_id = ?")
            .bind(format!("demo-account-{account}"))
            .fetch_one(db)
            .await?;
        let goal = goals::Details {
            name: name.into(),
            target: Money::usd(cents),
            by_day,
            account_id: Some(account_id),
        };
        goals::save(db, None, &goal).await?;
    }
    for (loan, rate) in [(LOAN, 700), (CAR, 589)] {
        let id = sqlx::query_scalar("SELECT id FROM accounts WHERE provider_id = ?")
            .bind(format!("demo-account-{loan}"))
            .fetch_one(db)
            .await?;
        let details = CardPlan {
            extra: if loan == CAR { 5_000 } else { 0 },
            rate: Some(rate),
            ..CardPlan::default()
        };
        plan::choose_card(db, today.checked_sub(DAYS.days())?, id, details).await?;
    }
    sqlx::query(
        "UPDATE accounts SET property_id = (SELECT id FROM accounts WHERE name = ?)
         WHERE provider_id = ?",
    )
    .bind(ACCOUNTS[HOUSE].0)
    .bind(format!("demo-account-{LOAN}"))
    .execute(db)
    .await?;
    // The other card shows what it looks like before anyone fills this in.
    let card = sqlx::query_scalar("SELECT id FROM accounts WHERE provider_id = ?")
        .bind(format!("demo-account-{CASH_BACK}"))
        .fetch_one(db)
        .await?;
    let details = CardPlan {
        extra: 17_500,
        minimum: Some(4_000),
        due_day: Some(today.checked_add(6.days())?.day()),
        rate: Some(2_499),
    };
    plan::choose_card(db, today.checked_sub(DAYS.days())?, card, details).await?;
    Ok(added)
}

/// Everyday spending: account, merchant, days between visits, and the range of amounts in cents.
const HABITS: [(usize, &str, u64, i64, i64); 14] = [
    (CHECKING, "Corner Market", 4, 3_200, 11_800),
    (CHECKING, "Corner Coffee", 7, 425, 825),
    (CHECKING, "Green Basket", 7, 7_500, 15_500),
    (CHECKING, "Maple Hardware", 21, 2_000, 9_000),
    (CASH_BACK, "Noodle House", 11, 2_800, 6_400),
    (CASH_BACK, "Fuel Stop", 9, 3_400, 5_200),
    (CASH_BACK, "Harbor Pharmacy", 16, 900, 3_800),
    (CASH_BACK, "Oak Street Bakery", 6, 650, 2_100),
    (CASH_BACK, "Taqueria Luna", 9, 1_800, 4_600),
    (CASH_BACK, "Homeroom Goods", 19, 2_500, 9_500),
    (CASH_BACK, "City Transit", 5, 275, 550),
    (CASH_BACK, "Paper Lantern Books", 24, 1_200, 3_900),
    (TRAVEL, "Skylark Air", 41, 14_000, 26_000),
    (TRAVEL, "Pine Lodge", 37, 9_000, 18_000),
];

/// Monthly bills: account, merchant, days since the last one, and the amount in cents.
const MONTHLY: [(usize, &str, i64, i64); 12] = [
    (CASH_BACK, "Ironworks Gym", 24, 4_500),
    (CASH_BACK, "StreamBox", 3, 1_799),
    (CASH_BACK, "Tunewave Family", 18, 1_699),
    (CASH_BACK, "PlayPort", 7, 1_499),
    (CASH_BACK, "Cloud Locker", 12, 999),
    (CHECKING, "Electric", 28, 14_200),
    (CHECKING, "Internet", 27, 8_000),
    (CHECKING, "Home Loan Payment", 25, 215_000),
    (CHECKING, "Little Oaks Childcare", 21, 195_000),
    (CHECKING, "Prairie Mutual Insurance", 16, 34_200),
    (CHECKING, "City Water", 13, 7_650),
    (CHECKING, "Car Loan Payment", 27, 31_500),
];

fn entries(today: Date) -> Result<Vec<Entry>> {
    let start = today.checked_sub(DAYS.days())?;
    let ago = |days: i64| today.checked_sub(days.days());
    let mut chance = Chance(0x5712_a116);
    let mut all = Vec::new();
    let mut add = |account, day, cents, description| {
        all.push(Entry {
            account,
            day,
            cents,
            description,
            pending: false,
        });
    };

    // The newest entries are the ones on the home design.
    add(CHECKING, today, -8_412, "Corner Market");
    add(CASH_BACK, ago(1)?, -4_630, "Fuel Stop");
    add(CASH_BACK, ago(5)?, -6_240, "Noodle House");

    for (account, name, gap, low, high) in HABITS {
        let mut back = 6 + chance.below(gap) as i64;
        while back <= DAYS {
            let cents = low + chance.below((high - low) as u64) as i64;
            add(account, ago(back)?, -cents, name);
            back += (gap - gap / 3 + chance.below(gap * 2 / 3 + 1)) as i64;
        }
    }
    for (account, name, last, cents) in MONTHLY {
        let latest = ago(last)?;
        for month in 0.. {
            let day = latest.checked_sub(month.months())?;
            if day < start {
                break;
            }
            let cents = match name {
                // The price went up with the latest charge.
                "StreamBox" if month > 0 => 1_599,
                "Electric" => cents - 900 + chance.below(1_800) as i64,
                _ => cents,
            };
            add(account, day, -cents, name);
            if account == CHECKING && name == "Home Loan Payment" {
                add(LOAN, day, cents, "Payment received");
                add(LOAN, day, -131_250, "Interest");
            }
            if account == CHECKING && name == "Car Loan Payment" {
                add(CAR, day, cents, "Payment received");
            }
        }
    }
    for back in (3..=DAYS).step_by(7) {
        add(CASH_BACK, ago(back)?, -400, "News Daily");
    }
    for back in (4..=DAYS).step_by(14) {
        let day = ago(back)?;
        add(CHECKING, day, 420_000, "Paycheck");
        add(CHECKING, day, -40_000, "Transfer to Emergency Savings");
        add(EMERGENCY, day, 40_000, "Transfer from Everyday Checking");
        add(CHECKING, day, -30_000, "Transfer to Joint Savings");
        add(JOINT, day, 30_000, "Transfer from Everyday Checking");
    }
    for month in 0..3 {
        let day = ago(26)?.checked_sub(month.months())?;
        if day >= start {
            add(EMERGENCY, day, 3_100, "Interest");
        }
    }

    // Each card payment covers what was charged since the one before it.
    for (card, name) in [
        (CASH_BACK, "Cash Back Card Payment"),
        (TRAVEL, "Travel Card Payment"),
    ] {
        let mut from = start;
        for month in (0..3).rev() {
            let day = ago(11)?.checked_sub(month.months())?;
            let charged: i64 = all
                .iter()
                .filter(|e| e.account == card && e.day >= from && e.day < day && e.cents < 0)
                .map(|e| e.cents)
                .sum();
            from = day;
            if charged < 0 {
                for (account, cents, description) in [
                    (CHECKING, charged, name),
                    (card, -charged, "Payment, thank you"),
                ] {
                    all.push(Entry {
                        account,
                        day,
                        cents,
                        description,
                        pending: false,
                    });
                }
            }
        }
    }
    all.iter_mut()
        .filter(|e| e.day == today)
        .for_each(|e| e.pending = true);
    all.sort_by_key(|e| e.day);
    Ok(all)
}

/// SplitMix64. The same seed gives the same household every time.
struct Chance(u64);

impl Chance {
    fn below(&mut self, limit: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (z ^ (z >> 31)) % limit
    }
}
