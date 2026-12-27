//! OFX and QFX files. Version 1 is SGML, where values have no closing tag, and version 2 is
//! XML. Both nest the same tags, so one small reader handles both.

use jiff::civil::Date;

use super::{Ids, OFX, Reading, tidy};
use crate::{
    accounts::Kind,
    import::Incoming,
    money::{Currency, Money},
};

/// One account in a file. A file can hold several.
#[derive(Debug)]
pub struct Account {
    pub institution: Option<String>,
    pub kind: Kind,
    /// The end of the account number, to tell two accounts apart.
    pub ending: Option<String>,
    pub currency: Currency,
    pub reading: Reading,
    pub balance: Option<(Date, Money)>,
}

pub fn is_ofx(text: &str) -> bool {
    text.to_ascii_uppercase().contains("<OFX>")
}

pub fn read(text: &str) -> Result<Vec<Account>, &'static str> {
    let institution = blocks(text, "FI")
        .first()
        .and_then(|fi| value(fi, "ORG"))
        .map(|org| tidy(&org));
    let mut accounts = Vec::new();
    for (tag, is_card) in [("STMTRS", false), ("CCSTMTRS", true)] {
        for block in blocks(text, tag) {
            accounts.push(account(block, is_card, institution.clone())?);
        }
    }
    if accounts.is_empty() {
        return Err("There are no bank or card transactions in that file.");
    }
    Ok(accounts)
}

fn account(
    block: &str,
    is_card: bool,
    institution: Option<String>,
) -> Result<Account, &'static str> {
    let currency = value(block, "CURDEF").unwrap_or_else(|| "USD".into());
    let currency: Currency = currency
        .to_uppercase()
        .parse()
        .map_err(|_| "That file doesn’t say which currency it uses.")?;
    let kind = match value(block, "ACCTTYPE").as_deref() {
        _ if is_card => Kind::CreditCard,
        Some("SAVINGS" | "MONEYMRKT" | "CD") => Kind::Savings,
        Some("CREDITLINE") => Kind::CreditLine,
        _ => Kind::Checking,
    };
    let ending = value(block, "ACCTID").map(|id| {
        let characters: Vec<char> = id.chars().collect();
        characters[characters.len().saturating_sub(4)..]
            .iter()
            .collect()
    });
    let mut reading = Reading::default();
    let mut ids = Ids::default();
    for (entry, raw) in (1..).zip(blocks(block, "STMTTRN")) {
        match transaction(raw, currency, &mut ids) {
            Ok(new) => reading.transactions.push(new),
            Err(problem) => reading.unread.push((entry, problem)),
        }
    }
    let balance = blocks(block, "LEDGERBAL").first().and_then(|b| {
        let day = day(&value(b, "DTASOF")?)?;
        Some((day, amount(&value(b, "BALAMT")?, currency)?))
    });
    Ok(Account {
        institution,
        kind,
        ending,
        currency,
        reading,
        balance,
    })
}

fn transaction(raw: &str, currency: Currency, ids: &mut Ids) -> Result<Incoming, &'static str> {
    let day = value(raw, "DTPOSTED")
        .and_then(|t| day(&t))
        .ok_or("no date we can read")?;
    let amount = value(raw, "TRNAMT")
        .and_then(|t| amount(&t, currency))
        .ok_or("no amount we can read")?;
    let words = value(raw, "NAME").or_else(|| value(raw, "MEMO"));
    let description = tidy(&words.unwrap_or_default());
    let provider_id = match value(raw, "FITID") {
        // Some banks start numbering again each month. With the day and amount in the ID, a
        // number that comes back can't hide a new transaction.
        Some(id) => format!("{}-{day}-{}-{id}", OFX.name, amount.minor),
        None => ids.next(OFX.name, day, amount, &description),
    };
    Ok(Incoming {
        provider_id,
        day,
        amount,
        description,
        pending: false,
        category: None,
        raw: raw.trim().to_owned(),
    })
}

/// The date as the bank wrote it, such as 20261221120000[-5:EST]. Its time zone is left alone,
/// so the day is the one on the bank's own statement.
fn day(text: &str) -> Option<Date> {
    let digits = text
        .get(..8)
        .filter(|d| d.bytes().all(|b| b.is_ascii_digit()))?;
    let year: i16 = digits[..4].parse().ok()?;
    (1970..=2100).contains(&year).then_some(())?;
    Date::new(year, digits[4..6].parse().ok()?, digits[6..].parse().ok()?).ok()
}

/// The standard allows a comma or a point before the decimals, and nothing between thousands.
fn amount(text: &str, currency: Currency) -> Option<Money> {
    Money::parse(&text.replace(',', "."), currency).ok()
}

/// What is between each `<TAG>` and its `</TAG>`.
fn blocks<'a>(text: &'a str, tag: &str) -> Vec<&'a str> {
    let upper = text.to_ascii_uppercase();
    let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(at) = upper[from..].find(&open) {
        let start = from + at + open.len();
        // If a closing tag is missing, the next opening one ends the block.
        let end = [&close, &open]
            .iter()
            .filter_map(|t| upper[start..].find(t.as_str()))
            .min()
            .map_or(text.len(), |n| start + n);
        found.push(&text[start..end]);
        from = end;
    }
    found
}

/// The text after a tag, up to the next tag or the end of the line.
fn value(block: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let start = block.to_ascii_uppercase().find(&open)? + open.len();
    let rest = &block[start..];
    let text = rest[..rest.find(['<', '\n']).unwrap_or(rest.len())].trim();
    let text = text
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&");
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    pub const SGML: &str = "OFXHEADER:100\nDATA:OFXSGML\nVERSION:102\n\n<OFX>\n\
        <SIGNONMSGSRSV1><SONRS><FI><ORG>First Prairie Bank<FID>1</FI></SONRS></SIGNONMSGSRSV1>\n\
        <BANKMSGSRSV1><STMTTRNRS><STMTRS><CURDEF>USD\n\
        <BANKACCTFROM><BANKID>000000000<ACCTID>000012345678<ACCTTYPE>SAVINGS</BANKACCTFROM>\n\
        <BANKTRANLIST><DTSTART>20261201<DTEND>20261226\n\
        <STMTTRN>\n<TRNTYPE>DEBIT\n<DTPOSTED>20261221233000[-5:EST]\n<TRNAMT>-62.40\n<FITID>A1\n\
        <NAME>NOODLE &amp; HOUSE\n<MEMO>Springfield\n</STMTTRN>\n\
        <STMTTRN><TRNTYPE>CREDIT<DTPOSTED>20261222<TRNAMT>4200<FITID>A2<MEMO>PAYCHECK</STMTTRN>\n\
        <STMTTRN><DTPOSTED>00000000<TRNAMT>1<FITID>A3</STMTTRN>\n\
        </BANKTRANLIST><LEDGERBAL><BALAMT>6480.22<DTASOF>20261226</LEDGERBAL>\n\
        </STMTRS></STMTTRNRS></BANKMSGSRSV1></OFX>";

    #[test]
    fn reads_version_1() {
        let accounts = read(SGML).unwrap();
        let [a] = &accounts[..] else { panic!() };
        assert_eq!(a.institution.as_deref(), Some("First Prairie Bank"));
        assert_eq!(a.kind, Kind::Savings);
        assert_eq!(a.ending.as_deref(), Some("5678"));
        assert_eq!(a.balance.unwrap().1, Money::usd(648_022));
        let [t, u] = &a.reading.transactions[..] else {
            panic!()
        };
        // The bank's own day, though it's already the 22nd in UTC.
        assert_eq!(t.day.to_string(), "2026-12-21");
        assert_eq!(t.amount, Money::usd(-6240));
        assert_eq!(t.description, "NOODLE & HOUSE");
        assert!(t.raw.contains("<MEMO>Springfield"));
        assert_eq!(
            (u.amount.minor, u.description.as_str()),
            (420_000, "PAYCHECK")
        );
        assert_eq!(a.reading.unread, [(3, "no date we can read")]);
    }

    #[test]
    fn reads_version_2_with_several_accounts() {
        let statement = |tag: &str, id: &str| {
            format!(
                "<{tag}><CURDEF>USD</CURDEF><CCACCTFROM><ACCTID>{id}</ACCTID></CCACCTFROM>\
                 <BANKTRANLIST><STMTTRN><TRNTYPE>DEBIT</TRNTYPE><DTPOSTED>20261221</DTPOSTED>\
                 <TRNAMT>-62,40</TRNAMT><FITID>1</FITID><NAME>Noodle House</NAME></STMTTRN>\
                 </BANKTRANLIST></{tag}>"
            )
        };
        let text = format!(
            "<?xml version=\"1.0\"?><OFX>{}{}</OFX>",
            statement("CCSTMTRS", "1111"),
            statement("CCSTMTRS", "2222")
        );
        let accounts = read(&text).unwrap();
        assert_eq!(accounts.len(), 2);
        for a in &accounts {
            assert_eq!(a.kind, Kind::CreditCard);
            assert_eq!(a.reading.transactions.len(), 1);
            assert_eq!(a.reading.transactions[0].amount.minor, -6240);
            assert!(a.balance.is_none());
        }
        assert_eq!(accounts[1].ending.as_deref(), Some("2222"));
    }

    #[test]
    fn a_bank_that_reuses_its_numbers_does_not_hide_transactions() {
        let id = |day: &str| {
            let text = SGML.replace("20261221233000[-5:EST]", day);
            read(&text).unwrap()[0].reading.transactions[0]
                .provider_id
                .clone()
        };
        assert_eq!(id("20261221"), id("20261221120000"));
        assert_ne!(id("20261121"), id("20261221"));
    }

    #[test]
    fn refuses_files_without_bank_transactions() {
        assert!(read("<OFX><INVSTMTMSGSRSV1></INVSTMTMSGSRSV1></OFX>").is_err());
    }
}
