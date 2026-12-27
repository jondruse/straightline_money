//! Reads bank data over the SimpleFIN protocol, <https://www.simplefin.org/protocol.html>.
//!
//! A person pastes a setup token, which works once. It is exchanged for an access link that
//! holds a password. That link never appears in an error, a log or a page: `Access` has no
//! `Debug`, and the errors here never repeat what the HTTP client says.

use std::time::Duration;

use base64::{
    Engine,
    alphabet::{STANDARD, URL_SAFE},
    engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig},
    prelude::BASE64_STANDARD,
};
use jiff::{Timestamp, civil::Date, tz::TimeZone};
use serde::Deserialize;
use serde_json::value::RawValue;
use ureq::Agent;
use url::Url;

use crate::{
    accounts::Kind,
    import::{Incoming, Source, Statement},
    money::{Currency, Money},
    sync::{Fetched, FetchedAccount, Note, Problem},
};

/// Also the provider's name in the database.
pub const SOURCE: Source = Source {
    name: "simplefin",
    updates: true,
};

const MAX_BYTES: u64 = 64 * 1024 * 1024;
const MAX_REDIRECTS: usize = 3;
const MIDNIGHT: i64 = 86_400;

/// Makes the requests. Each one waits, so call it from `spawn_blocking`.
#[derive(Clone)]
pub struct Client {
    agent: Agent,
    schemes: &'static [&'static str],
}

impl Default for Client {
    fn default() -> Self {
        Self::new(&["https"])
    }
}

/// Where a setup token leads.
pub struct Token(Url);

/// The link with a password in it.
pub struct Access(Url);

impl Access {
    /// Only for encrypting it.
    pub fn reveal(&self) -> &str {
        self.0.as_str()
    }
}

impl Client {
    /// Tests use this to reach a fake bank without a certificate. Everything else is HTTPS only.
    pub fn for_tests() -> Self {
        Self::new(&["https", "http"])
    }

    fn new(schemes: &'static [&'static str]) -> Self {
        let agent = Agent::config_builder()
            .https_only(schemes == ["https"])
            .http_status_as_error(false)
            // Followed below instead, where the password can be kept from other servers.
            .max_redirects(0)
            .max_redirects_will_error(false)
            .timeout_connect(Some(Duration::from_secs(20)))
            // The first request can take SimpleFIN a while.
            .timeout_global(Some(Duration::from_secs(180)))
            .user_agent("straightline")
            .build()
            .new_agent();
        Self { agent, schemes }
    }

    fn url(&self, text: &str) -> Option<Url> {
        let url = Url::parse(text.trim()).ok()?;
        (self.schemes.contains(&url.scheme()) && url.has_host()).then_some(url)
    }

    /// Returns nothing if this isn't a whole setup token.
    pub fn read_token(&self, text: &str) -> Option<Token> {
        let lenient = GeneralPurposeConfig::new()
            .with_decode_padding_mode(DecodePaddingMode::Indifferent)
            .with_decode_allow_trailing_bits(true);
        let text: String = text.split_whitespace().collect();
        let bytes = GeneralPurpose::new(&STANDARD, lenient)
            .decode(&text)
            .or_else(|_| GeneralPurpose::new(&URL_SAFE, lenient).decode(&text))
            .ok()?;
        let url = self.url(str::from_utf8(&bytes).ok()?)?;
        let has_code = url.path().trim_end_matches('/').rsplit('/').next();
        has_code.filter(|c| !c.is_empty())?;
        url.username().is_empty().then_some(Token(url))
    }

    pub fn read_access(&self, text: &str) -> Option<Access> {
        let url = self.url(text)?;
        (!url.username().is_empty()).then_some(Access(url))
    }

    /// Exchanges a token for access. This works once, so the result must not get lost.
    pub fn claim(&self, token: &Token) -> Result<Access, Problem> {
        let mut answer = self
            .agent
            .post(token.0.as_str())
            .send_empty()
            .map_err(|_| Problem::Unreachable)?;
        match answer.status().as_u16() {
            200..=299 => {}
            400..=499 => return Err(Problem::Refused),
            _ => return Err(Problem::Unreachable),
        }
        let text = answer.body_mut().read_to_string();
        self.read_access(&text.map_err(|_| Problem::Unreadable)?)
            .ok_or(Problem::Unreadable)
    }

    /// Gets every account, and the transactions since a moment.
    pub fn fetch(&self, access: &Access, since: Timestamp) -> Result<Fetched, Problem> {
        let Some(middle) = split(since, Timestamp::now()) else {
            return self.fetch_range(access, since, None);
        };
        let older = self.fetch_range(access, since, Some(middle))?;
        let mut found = self.fetch_range(access, middle, None)?;
        found.add_older(older);
        Ok(found)
    }

    fn fetch_range(
        &self,
        access: &Access,
        since: Timestamp,
        until: Option<Timestamp>,
    ) -> Result<Fetched, Problem> {
        let mut url = access.0.clone();
        let decode = |text: &str| {
            let pairs = format!("a={}", text.replace('+', "%2B"));
            url::form_urlencoded::parse(pairs.as_bytes())
                .next()
                .map(|(_, v)| v.into_owned())
                .unwrap_or_default()
        };
        let name = decode(url.username());
        let password = decode(url.password().unwrap_or_default());
        let sign_in = format!(
            "Basic {}",
            BASE64_STANDARD.encode(format!("{name}:{password}"))
        );
        // Neither fails for a web address.
        let _ = url.set_username("");
        let _ = url.set_password(None);
        let path = format!("{}/accounts", url.path().trim_end_matches('/'));
        url.set_path(&path);
        url.query_pairs_mut()
            .append_pair("version", "2")
            .append_pair("pending", "1")
            .append_pair("start-date", &since.as_second().to_string());
        if let Some(until) = until {
            url.query_pairs_mut()
                .append_pair("end-date", &until.as_second().to_string());
        }

        let home = url.origin();
        for _ in 0..=MAX_REDIRECTS {
            let mut request = self.agent.get(url.as_str());
            if url.origin() == home {
                request = request.header("Authorization", &sign_in);
            }
            let mut answer = request.call().map_err(|_| Problem::Unreachable)?;
            match answer.status().as_u16() {
                200 => {
                    let body = answer.body_mut().with_config().limit(MAX_BYTES);
                    let text = body.read_to_string().map_err(|_| Problem::Unreadable)?;
                    let tz = TimeZone::system();
                    return read(&text, since, Timestamp::now(), &tz);
                }
                300..=399 => {
                    let next = answer.headers().get("location");
                    url = next
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| url.join(v).ok())
                        .filter(|u| self.schemes.contains(&u.scheme()))
                        .ok_or(Problem::Unreadable)?;
                }
                401 | 403 => return Err(Problem::Refused),
                402 => return Err(Problem::Unpaid),
                _ => return Err(Problem::Unreachable),
            }
        }
        Err(Problem::Unreadable)
    }
}

/// Where to cut a time that is too long for one request. SimpleFIN warns at nearly 45 days, and
/// says that it may leave out the rest one day. Nothing here asks for more than twice that.
fn split(since: Timestamp, now: Timestamp) -> Option<Timestamp> {
    let half = (now.as_second() - since.as_second()) / 2;
    if half * 2 <= 44 * MIDNIGHT {
        return None;
    }
    Timestamp::from_second(since.as_second() + half).ok()
}

/// How many requests `Client::fetch` makes.
pub fn requests(since: Timestamp) -> usize {
    1 + usize::from(split(since, Timestamp::now()).is_some())
}

/// What the server sends. Version 1 servers have `errors` and `org` where version 2 has
/// `errlist` and `connections`.
#[derive(Deserialize)]
struct AccountSet {
    #[serde(default)]
    errlist: Vec<ServerNote>,
    #[serde(default)]
    errors: Vec<String>,
    #[serde(default)]
    connections: Vec<Connection>,
    accounts: Vec<Box<RawValue>>,
}

#[derive(Deserialize)]
struct ServerNote {
    #[serde(default)]
    code: String,
    #[serde(default)]
    msg: String,
    conn_id: Option<String>,
    account_id: Option<String>,
}

#[derive(Deserialize)]
struct Connection {
    conn_id: String,
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct Account {
    id: String,
    #[serde(default)]
    name: String,
    conn_id: Option<String>,
    conn_name: Option<String>,
    org: Option<Org>,
    currency: String,
    balance: String,
    #[serde(rename = "balance-date")]
    balance_date: i64,
    transactions: Option<Vec<Box<RawValue>>>,
}

#[derive(Deserialize)]
struct Org {
    id: Option<String>,
    name: Option<String>,
    domain: Option<String>,
}

#[derive(Deserialize)]
struct Transaction {
    id: String,
    #[serde(default)]
    posted: Option<i64>,
    #[serde(default)]
    transacted_at: Option<i64>,
    amount: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    pending: Option<bool>,
    #[serde(default)]
    extra: Option<serde_json::Value>,
}

fn read(text: &str, since: Timestamp, now: Timestamp, tz: &TimeZone) -> Result<Fetched, Problem> {
    let set: AccountSet = serde_json::from_str(text).map_err(|_| Problem::Unreadable)?;
    if set.errlist.iter().any(|e| e.code == "gen.auth") {
        return Err(Problem::Refused);
    }
    let mut found = Fetched::default();
    for bank in set.connections {
        found.add_bank(&bank.conn_id, &bank.name);
    }
    let mut accounts = Vec::new();
    for raw in &set.accounts {
        match serde_json::from_str::<Account>(raw.get()) {
            Ok(account) => accounts.push(account),
            Err(_) => found.notes.push(Note::plain(
                "SimpleFIN sent an account that couldn’t be read.",
            )),
        }
    }
    // An ID is only unique at its bank.
    let ids: Vec<String> = accounts.iter().map(|a| a.id.clone()).collect();
    let mut keys = Vec::new();
    for account in accounts {
        let org = account.org.as_ref();
        let bank_id = account
            .conn_id
            .clone()
            .or_else(|| org.and_then(|o| o.id.clone().or(o.domain.clone()).or(o.name.clone())));
        if let Some(id) = &bank_id {
            let name = account
                .conn_name
                .as_ref()
                .or_else(|| org.and_then(|o| o.name.as_ref().or(o.domain.as_ref())));
            found.add_bank(id, name.map_or("", String::as_str));
        }
        let shared = ids.iter().filter(|id| **id == account.id).count() > 1;
        let key = match &bank_id {
            Some(bank) if shared => format!("{bank}/{}", account.id),
            _ => account.id.clone(),
        };
        keys.push((account.id.clone(), key.clone()));
        let name = tidy(&account.name, 60).unwrap_or_else(|| "Unnamed account".into());
        let (Ok(currency), Some(balance_day)) = (
            account.currency.parse::<Currency>(),
            day(account.balance_date, tz),
        ) else {
            found.notes.push(Note::plain(&format!(
                "{name} was left out, because it isn’t in a regular currency."
            )));
            continue;
        };
        let mut unread = 0;
        let mut transactions = Vec::new();
        for raw in account.transactions.iter().flatten() {
            match read_transaction(raw.get(), currency, now, tz) {
                Some(new) => transactions.push(new),
                None => unread += 1,
            }
        }
        let balance = Money::parse(account.balance.trim(), currency).ok();
        if unread > 0 || balance.is_none() {
            found.notes.push(Note {
                account_id: Some(key.clone()),
                ..Note::plain(&match unread {
                    0 => format!("The balance of {name} couldn’t be read."),
                    1 => format!("A transaction in {name} couldn’t be read."),
                    n => format!("{n} transactions in {name} couldn’t be read."),
                })
            });
        }
        let is_complete = unread == 0 && account.transactions.is_some();
        found.accounts.push(FetchedAccount {
            kind: guess_kind(&name, balance),
            provider_id: key,
            bank_id,
            name,
            currency,
            statement: Statement {
                source: SOURCE,
                transactions,
                balance: balance.map(|b| (balance_day, b)),
                complete_since: is_complete.then(|| since.to_zoned_datetime(tz.clone()).date()),
            },
        });
    }
    let old_style = set.errors.into_iter().map(|msg| ServerNote {
        code: String::new(),
        msg,
        conn_id: None,
        account_id: None,
    });
    let has_new_style = !set.errlist.is_empty();
    let old_style = old_style.filter(|_| !has_new_style);
    for note in set.errlist.into_iter().chain(old_style) {
        let Some(message) = tidy(&note.msg, 300) else {
            continue;
        };
        let mut bank_id = note.conn_id;
        if bank_id.is_none() && note.code.is_empty() {
            // Version 1 only names the bank in the message.
            let named = found.banks.iter().filter(|b| message.contains(&b.name));
            bank_id = named.map(|b| b.provider_id.clone()).next();
        }
        let is_v1_sign_in = note.code.is_empty() && message.contains("attention");
        let account_id = note.account_id.map(|id| {
            let key = keys.iter().find(|(plain, _)| *plain == id);
            key.map_or(id, |(_, key)| key.clone())
        });
        found.doubt(bank_id.as_deref(), account_id.as_deref());
        found.notes.push(Note {
            needs_sign_in: note.code == "con.auth" || is_v1_sign_in,
            bank_id,
            account_id,
            message,
        });
    }
    Ok(found)
}

/// Reads one transaction, which is also how a stored original is read again.
pub fn read_transaction(
    raw: &str,
    currency: Currency,
    now: Timestamp,
    tz: &TimeZone,
) -> Option<Incoming> {
    let new: Transaction = serde_json::from_str(raw).ok()?;
    let moment = |m: Option<i64>| m.filter(|s| *s > 0);
    let posted = moment(new.posted);
    let pending = new.pending.unwrap_or(false) || posted.is_none();
    let when = posted.or(moment(new.transacted_at));
    let words = |name: &str| new.extra.as_ref()?.get(name)?.as_str().map(str::to_owned);
    Some(Incoming {
        provider_id: Some(new.id).filter(|id| !id.is_empty())?,
        day: day(when.unwrap_or(now.as_second()), tz)?,
        amount: Money::parse(new.amount.trim(), currency).ok()?,
        description: tidy(&new.description, 300).unwrap_or_else(|| "No description".into()),
        pending,
        category: words("category"),
        raw: raw.to_owned(),
    })
}

/// Banks that only know the day send midnight in UTC, which would be the day before here.
fn day(seconds: i64, tz: &TimeZone) -> Option<Date> {
    let moment = Timestamp::from_second(seconds).ok()?;
    let is_plain_day = seconds % MIDNIGHT == 0;
    let tz = if is_plain_day { &TimeZone::UTC } else { tz };
    Some(moment.to_zoned_datetime(tz.clone()).date())
}

/// Text from a bank, on one line and not endless. Pages escape it like any other text.
fn tidy(text: &str, longest: usize) -> Option<String> {
    let plain: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let words: Vec<&str> = plain.split_whitespace().collect();
    let tidy: String = words.join(" ").chars().take(longest).collect();
    (!tidy.is_empty()).then_some(tidy)
}

/// SimpleFIN doesn't say what kind of account it is, so people are asked to check this.
fn guess_kind(name: &str, balance: Option<Money>) -> Kind {
    let name = name.to_lowercase();
    let words: Vec<&str> = name.split(|c: char| !c.is_alphanumeric()).collect();
    let has = |any: &[&str]| any.iter().any(|w| words.contains(w));
    let is_line = ["home equity", "equity line", "line of credit"];
    if has(&["heloc"]) || is_line.iter().any(|w| name.contains(w)) {
        Kind::CreditLine
    } else if has(&["mortgage"]) || name.contains("home loan") {
        Kind::Mortgage
    } else if has(&["loan", "loans", "lending"]) {
        Kind::Loan
    } else if has(&["checking", "chequing"]) {
        Kind::Checking
    } else if has(&["savings", "saving", "saver", "cd"]) || name.contains("money market") {
        Kind::Savings
    } else if has(&[
        "ira",
        "roth",
        "401k",
        "403b",
        "529",
        "hsa",
        "brokerage",
        "investment",
    ]) {
        Kind::Other
    } else if has(&["card", "visa", "mastercard", "amex", "credit"])
        || balance.is_some_and(|b| b.minor < 0)
    {
        Kind::CreditCard
    } else {
        Kind::Checking
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode(text: &str) -> String {
        BASE64_STANDARD.encode(text)
    }

    #[test]
    fn reads_whole_tokens_for_https_only() {
        let client = Client::default();
        let good = encode("https://bank.example/simplefin/claim/ABC123");
        assert!(client.read_token(&good).is_some());
        // As people paste them.
        let broken = format!(" {}\n{} ", &good[..20], good[20..].trim_end_matches('='));
        assert!(client.read_token(&broken).is_some());
        for bad in [
            "",
            "hello",
            &good[8..],
            &encode("http://bank.example/claim/ABC"),
            &encode("file:///etc/passwd"),
            &encode("https://bank.example/"),
            &encode("https://a:b@bank.example/claim/ABC"),
        ] {
            assert!(client.read_token(bad).is_none(), "{bad}");
        }
        assert!(
            client
                .read_access("https://a:b@bank.example/simplefin")
                .is_some()
        );
        assert!(
            client
                .read_access("http://a:b@bank.example/simplefin")
                .is_none()
        );
        assert!(
            client
                .read_access("https://bank.example/simplefin")
                .is_none()
        );
    }

    #[test]
    fn finds_the_day_that_the_bank_means() {
        let tz = TimeZone::get("America/New_York").unwrap();
        let on = |text: &str| {
            let moment: Timestamp = text.parse().unwrap();
            day(moment.as_second(), &tz).unwrap().to_string()
        };
        assert_eq!(on("2026-12-20T00:00:00Z"), "2026-12-20");
        assert_eq!(on("2026-12-20T12:00:00Z"), "2026-12-20");
        assert_eq!(on("2026-12-21T02:30:00Z"), "2026-12-20");
    }

    #[test]
    fn guesses_kinds() {
        for (name, cents, kind) in [
            ("Everyday Checking (1234)", 100, Kind::Checking),
            ("Emergency Savings", 100, Kind::Savings),
            ("Cash Back Card", 0, Kind::CreditCard),
            ("Platinum", -5000, Kind::CreditCard),
            ("Home Loan", 0, Kind::Mortgage),
            ("Auto Loan 22", -1, Kind::Loan),
            ("HELOC 0042", -1, Kind::CreditLine),
            ("Home Equity Line", -1, Kind::CreditLine),
            ("Roth IRA", 1, Kind::Other),
            ("Miranda", 1, Kind::Checking),
        ] {
            assert_eq!(guess_kind(name, Some(Money::usd(cents))), kind, "{name}");
        }
    }

    #[test]
    fn reads_version_1_too() {
        let text = r#"{"errors": ["Connection to Old Bank may need attention"], "accounts": [
            {"org": {"domain": "old.example", "name": "Old Bank"}, "id": "A", "name": "Checking",
             "currency": "USD", "balance": "1.5", "balance-date": 1798000000, "transactions": [
                {"id": "T", "posted": 0, "amount": "-2.00", "description": " Tea\n House "},
                {"id": "U", "posted": 1797000000, "amount": "-2.001", "description": "Odd"}]},
            {"id": "M", "name": "Miles", "currency": "https://air.example/miles",
             "balance": "5", "balance-date": 1798000000}]}"#;
        let now = Timestamp::from_second(1_798_000_000).unwrap();
        let found = read(text, now, now, &TimeZone::UTC).ok().unwrap();
        assert_eq!(found.banks[0].name, "Old Bank");
        assert_eq!(found.accounts.len(), 1);
        let statement = &found.accounts[0].statement;
        assert_eq!(statement.transactions.len(), 1);
        assert_eq!(statement.transactions[0].description, "Tea House");
        assert!(statement.transactions[0].pending);
        assert_eq!(statement.complete_since, None);
        assert_eq!(found.notes.len(), 3);
        let bank = found.notes.iter().find(|n| n.needs_sign_in).unwrap();
        assert_eq!(bank.bank_id.as_deref(), Some("old.example"));
        assert!(read("<html>", now, now, &TimeZone::UTC).is_err());
    }
}
