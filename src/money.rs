//! Exact money. Nothing here, or anywhere else, puts an amount in a floating point number.

use std::{fmt, str::FromStr};

use anyhow::{Context, Error, Result, bail, ensure};

/// An ISO 4217 code, such as USD.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Currency([u8; 3]);

impl Currency {
    pub const USD: Self = Self(*b"USD");

    pub fn code(&self) -> &str {
        str::from_utf8(&self.0).expect("codes are ASCII")
    }

    /// Digits after the decimal point: 2 for dollars, 0 for yen, 3 for dinars.
    pub fn decimals(self) -> u32 {
        match &self.0 {
            b"BIF" | b"CLP" | b"DJF" | b"GNF" | b"ISK" | b"JPY" | b"KMF" | b"KRW" | b"PYG"
            | b"RWF" | b"UGX" | b"UYI" | b"VND" | b"VUV" | b"XAF" | b"XOF" | b"XPF" => 0,
            b"BHD" | b"IQD" | b"JOD" | b"KWD" | b"LYD" | b"OMR" | b"TND" => 3,
            b"CLF" | b"UYW" => 4,
            _ => 2,
        }
    }
}

impl FromStr for Currency {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self> {
        let code: [u8; 3] = text
            .as_bytes()
            .try_into()
            .ok()
            .filter(|c: &[u8; 3]| c.iter().all(u8::is_ascii_uppercase))
            .with_context(|| format!("{text:?} is not a currency code"))?;
        Ok(Self(code))
    }
}

impl fmt::Display for Currency {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl fmt::Debug for Currency {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

/// An amount in a currency's smallest unit. Money out, and debts, are negative.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Money {
    pub minor: i64,
    pub currency: Currency,
}

impl Money {
    pub const fn new(minor: i64, currency: Currency) -> Self {
        Self { minor, currency }
    }

    pub const fn usd(cents: i64) -> Self {
        Self::new(cents, Currency::USD)
    }

    /// Reads a plain decimal such as `-1284.6`, the form that providers send.
    /// Anything that can't be stored exactly is an error, never rounded.
    pub fn parse(text: &str, currency: Currency) -> Result<Self> {
        let problem = || format!("{text:?} is not an amount in {currency}");
        let (negative, digits) = match text.as_bytes().first() {
            Some(b'-') => (true, &text[1..]),
            Some(b'+') => (false, &text[1..]),
            _ => (false, text),
        };
        let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
        let all_digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
        ensure!(
            !(whole.is_empty() && fraction.is_empty()) && all_digits(whole) && all_digits(fraction),
            problem()
        );
        let decimals = currency.decimals() as usize;
        let (kept, extra) = fraction.split_at(fraction.len().min(decimals));
        if extra.bytes().any(|b| b != b'0') {
            bail!("{}: it has too many decimals", problem());
        }
        // The sign goes in first, so that the smallest i64 can be read too.
        let sign = if negative { "-" } else { "" };
        let minor = format!("{sign}{whole}{kept:0<decimals$}")
            .parse()
            .with_context(problem)?;
        Ok(Self { minor, currency })
    }

    /// The same amount without its sign.
    pub fn size(self) -> Self {
        Self::new(self.minor.saturating_abs(), self.currency)
    }

    pub fn checked_add(self, other: Self) -> Result<Self> {
        ensure!(
            self.currency == other.currency,
            "{} and {} can't be added together",
            self.currency,
            other.currency
        );
        let minor = self
            .minor
            .checked_add(other.minor)
            .context("the total is too large")?;
        Ok(Self { minor, ..self })
    }
}

/// Such as `$6,480.22`, `−$1,284.60` or `1,200 JPY`.
impl fmt::Display for Money {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let decimals = self.currency.decimals();
        let unit = 10_u64.pow(decimals);
        let size = self.minor.unsigned_abs();
        let whole = (size / unit).to_string();
        let dollars = self.currency == Currency::USD;
        if self.minor < 0 {
            f.write_str("−")?;
        }
        if dollars {
            f.write_str("$")?;
        }
        for (i, digit) in whole.chars().enumerate() {
            if i > 0 && (whole.len() - i).is_multiple_of(3) {
                f.write_str(",")?;
            }
            write!(f, "{digit}")?;
        }
        if decimals > 0 {
            write!(f, ".{:0width$}", size % unit, width = decimals as usize)?;
        }
        if !dollars {
            write!(f, " {}", self.currency)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usd(text: &str) -> Result<i64> {
        Money::parse(text, Currency::USD).map(|m| m.minor)
    }

    #[test]
    fn reads_amounts_exactly() {
        for (text, cents) in [
            ("0", 0),
            ("0.1", 10),
            ("0.29", 29),
            ("-1284.60", -128_460),
            ("+4200", 420_000),
            (".5", 50),
            ("-0.01", -1),
            ("12.3400", 1234),
            ("-92233720368547758.08", i64::MIN),
        ] {
            assert_eq!(usd(text).unwrap(), cents, "{text}");
        }
    }

    #[test]
    fn refuses_what_it_can_not_store_exactly() {
        for text in [
            "",
            "-",
            ".",
            "1.005",
            "1,000",
            "$5",
            "1e3",
            "NaN",
            " 1",
            "--1",
            "-+1",
            "1.2.3",
            "١",
            "92233720368547758.08",
        ] {
            assert!(usd(text).is_err(), "{text:?}");
        }
    }

    #[test]
    fn follows_each_currency() {
        let yen: Currency = "JPY".parse().unwrap();
        let dinar: Currency = "KWD".parse().unwrap();
        assert_eq!(Money::parse("1200", yen).unwrap().minor, 1200);
        assert!(Money::parse("1200.5", yen).is_err());
        assert_eq!(Money::parse("1.234", dinar).unwrap().minor, 1234);
        for bad in ["usd", "US", "USDT", "", "$$$"] {
            assert!(bad.parse::<Currency>().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn shows_amounts_like_the_designs() {
        assert_eq!(Money::usd(18_432_000).to_string(), "$184,320.00");
        assert_eq!(Money::usd(-128_460).to_string(), "−$1,284.60");
        assert_eq!(Money::usd(-5).to_string(), "−$0.05");
        assert_eq!(
            Money::usd(i64::MIN).to_string(),
            "−$92,233,720,368,547,758.08"
        );
        let yen = Money::new(1200, "JPY".parse().unwrap());
        assert_eq!(yen.to_string(), "1,200 JPY");
    }

    #[test]
    fn never_mixes_currencies_or_overflows() {
        let euro = Money::new(1, "EUR".parse().unwrap());
        assert!(Money::usd(1).checked_add(euro).is_err());
        assert!(Money::usd(i64::MAX).checked_add(Money::usd(1)).is_err());
        let sum = Money::usd(10).checked_add(Money::usd(20)).unwrap();
        assert_eq!(sum, Money::usd(30));
    }
}
