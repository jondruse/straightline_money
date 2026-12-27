//! Takes alerts to the email address, ntfy topic or webhook that people chose. Nothing else
//! gets them.
//!
//! Addresses can hold secrets, so they are encrypted in the database and never appear in an
//! error, a log or a page: `Details` has no `Debug`, and no error here repeats one.

use std::{sync::Arc, time::Duration};

use anyhow::{Context, Result};
use jiff::civil::DateTime;
use lettre::{
    Address, Message, SmtpTransport, Transport,
    message::{Mailbox, header::ContentType},
    transport::smtp::{
        authentication::Credentials,
        client::{Tls, TlsParameters},
    },
};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, SqlitePool};
use tokio::sync::Mutex;
use ureq::Agent;
use url::Url;

use crate::{
    alerts::{self, Alert, Tell},
    key::Key,
    now,
};

const PURPOSE: &str = "alert destination";
const TIMEOUT: Duration = Duration::from_secs(20);
/// Nobody wants to be woken up by a water bill.
pub const FIRST_HOUR: i8 = 8;
pub const LAST_HOUR: i8 = 22;
/// After this, an alert that couldn't be sent is old news.
const STALE_SECONDS: i64 = 3 * 86_400;
const MOST_IN_ONE: usize = 15;
const TICK: Duration = Duration::from_secs(300);

/// Where to send, with its secrets.
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Details {
    Email {
        host: String,
        port: u16,
        encryption: Encryption,
        username: String,
        password: String,
        from: String,
        to: Vec<String>,
    },
    Ntfy {
        /// The server, without the topic.
        server: String,
        topic: String,
        token: String,
    },
    Webhook {
        url: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Encryption {
    /// From the start, usually on port 465.
    Tls,
    /// After a greeting, usually on port 587. Never goes on without it.
    Starttls,
    /// Only for a mail server on the same network, and never with a password.
    None,
}

impl Encryption {
    pub const ALL: [(Self, &str, &str); 3] = [
        (Self::Starttls, "starttls", "STARTTLS, usually port 587"),
        (Self::Tls, "tls", "TLS, usually port 465"),
        (Self::None, "none", "None, for your own network"),
    ];

    pub fn from_name(name: &str) -> Option<Self> {
        let known = Self::ALL.into_iter().find(|(_, n, _)| *n == name);
        known.map(|(encryption, ..)| encryption)
    }
}

/// Reads an address that a person typed. A name and password in it would be easy to leak.
pub fn read_url(text: &str) -> Option<Url> {
    let url = Url::parse(text.trim()).ok()?;
    let is_plain = url.username().is_empty() && url.password().is_none();
    (matches!(url.scheme(), "http" | "https") && url.has_host() && is_plain).then_some(url)
}

/// Splits `https://ntfy.sh/topic` into its server and topic.
pub fn read_topic(text: &str) -> Option<(String, String)> {
    let mut url = read_url(text)?;
    let path = url.path().trim_end_matches('/').to_owned();
    let (before, topic) = path.rsplit_once('/')?;
    let is_topic = (1..=64).contains(&topic.len())
        && topic
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if !is_topic || url.query().is_some() {
        return None;
    }
    url.set_path(&format!("{before}/"));
    url.set_fragment(None);
    Some((url.into(), topic.to_owned()))
}

pub fn is_email(text: &str) -> bool {
    text.parse::<Address>().is_ok()
}

impl Details {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Email { .. } => "email",
            Self::Ntfy { .. } => "ntfy",
            Self::Webhook { .. } => "webhook",
        }
    }

    /// For people to recognize it. Topics and paths work like passwords, so they stay out.
    fn label(&self) -> String {
        let host = |text: &str| {
            let url = Url::parse(text).ok();
            let host = url.as_ref().and_then(Url::host_str);
            host.unwrap_or_default().to_owned()
        };
        match self {
            Self::Email { to, .. } => to.join(", "),
            Self::Ntfy { server, .. } => host(server),
            Self::Webhook { url } => host(url),
        }
    }
}

/// Why something wasn't sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    /// The key file isn't the one that this was encrypted with.
    Locked,
    Refused,
    /// The mail server doesn't offer the encryption that was asked for.
    Insecure,
    Rejected,
    Unreachable,
}

impl Problem {
    const ALL: [Self; 5] = [
        Self::Locked,
        Self::Refused,
        Self::Insecure,
        Self::Rejected,
        Self::Unreachable,
    ];

    /// The name used in the database.
    fn name(self) -> &'static str {
        match self {
            Self::Locked => "locked",
            Self::Refused => "refused",
            Self::Insecure => "insecure",
            Self::Rejected => "rejected",
            Self::Unreachable => "unreachable",
        }
    }

    pub fn words(self) -> &'static str {
        match self {
            Self::Locked => "The key file has changed. Remove this and add it again.",
            Self::Refused => "It didn’t accept the password or token.",
            Self::Insecure => "No secure connection. Check the port and encryption.",
            Self::Rejected => "It answered with an error.",
            Self::Unreachable => "There’s no answer. Check the address.",
        }
    }
}

#[derive(Serialize)]
struct Item<'a> {
    id: i64,
    kind: &'a str,
    title: &'a str,
    text: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    link: Option<String>,
}

/// What goes out at once, so that a busy day is one message and not twenty.
struct Letter<'a> {
    title: String,
    text: String,
    link: Option<String>,
    items: Vec<Item<'a>>,
}

impl<'a> Letter<'a> {
    fn test() -> Self {
        Self {
            title: "Straightline can reach you here".into(),
            text: "This is a test. Alerts will look like this.".into(),
            link: None,
            items: Vec::new(),
        }
    }

    /// `home` is the server's address, if it's known.
    fn new(alerts: &'a [Alert], home: Option<&str>) -> Self {
        let link = |path: &str| home.map(|home| format!("{home}{path}"));
        let items = alerts
            .iter()
            .map(|a| Item {
                id: a.id,
                kind: &a.kind,
                title: &a.title,
                text: &a.body,
                link: link(&a.path),
            })
            .collect();
        if let [one] = alerts {
            return Self {
                title: one.title.clone(),
                text: one.body.clone(),
                link: link(&one.path),
                items,
            };
        }
        let lines = alerts.iter().take(MOST_IN_ONE);
        let mut lines: Vec<String> = lines.map(|a| format!("{}\n{}", a.title, a.body)).collect();
        if alerts.len() > MOST_IN_ONE {
            lines.push(format!("And {} more.", alerts.len() - MOST_IN_ONE));
        }
        Self {
            title: format!("{} alerts from Straightline", alerts.len()),
            text: lines.join("\n\n"),
            link: link("/alerts"),
            items,
        }
    }
}

/// Sends one letter. This waits, so call it from `spawn_blocking`.
fn send(details: &Details, letter: &Letter) -> Result<(), Problem> {
    match details {
        Details::Email { .. } => send_email(details, letter),
        Details::Ntfy {
            server,
            topic,
            token,
        } => {
            let mut body = serde_json::json!({
                "topic": topic, "title": letter.title, "message": letter.text
            });
            if let Some(link) = &letter.link {
                body["click"] = link.as_str().into();
            }
            post(server, token, &body)
        }
        Details::Webhook { url } => {
            let event = if letter.items.is_empty() {
                "test"
            } else {
                "alerts"
            };
            let body = serde_json::json!({
                "app": "straightline", "event": event, "title": letter.title,
                "text": letter.text, "alerts": letter.items
            });
            post(url, "", &body)
        }
    }
}

fn post(url: &str, token: &str, body: &serde_json::Value) -> Result<(), Problem> {
    let agent: Agent = Agent::config_builder()
        .http_status_as_error(false)
        // Following one could carry a token or a message to another server.
        .max_redirects(0)
        .max_redirects_will_error(false)
        .timeout_global(Some(TIMEOUT))
        .user_agent("straightline")
        .build()
        .new_agent();
    let mut request = agent.post(url).header("Content-Type", "application/json");
    if !token.is_empty() {
        request = request.header("Authorization", format!("Bearer {token}"));
    }
    let answer = request
        .send(body.to_string())
        .map_err(|_| Problem::Unreachable)?;
    match answer.status().as_u16() {
        200..=299 => Ok(()),
        401 | 403 => Err(Problem::Refused),
        _ => Err(Problem::Rejected),
    }
}

fn send_email(details: &Details, letter: &Letter) -> Result<(), Problem> {
    let Details::Email {
        host,
        port,
        encryption,
        username,
        password,
        from,
        to,
    } = details
    else {
        return Err(Problem::Rejected);
    };
    let mailbox = |name: Option<&str>, text: &str| {
        let address = text.parse().map_err(|_| Problem::Rejected)?;
        Ok(Mailbox::new(name.map(str::to_owned), address))
    };
    let mut message = Message::builder()
        .from(mailbox(Some("Straightline"), from)?)
        .subject(&letter.title)
        .header(ContentType::TEXT_PLAIN);
    for one in to {
        message = message.to(mailbox(None, one)?);
    }
    let link = letter.link.iter().map(|l| format!("\n\n{l}"));
    let text = letter.text.clone() + &link.collect::<String>() + "\n";
    let message = message.body(text).map_err(|_| Problem::Rejected)?;

    let secure = || TlsParameters::new(host.clone()).map_err(|_| Problem::Insecure);
    let mut transport = SmtpTransport::builder_dangerous(host.as_str())
        .port(*port)
        .timeout(Some(TIMEOUT))
        .tls(match encryption {
            Encryption::Tls => Tls::Wrapper(secure()?),
            Encryption::Starttls => Tls::Required(secure()?),
            Encryption::None => Tls::None,
        });
    if !username.is_empty() && *encryption != Encryption::None {
        transport = transport.credentials(Credentials::new(username.clone(), password.clone()));
    }
    transport.build().send(&message).map_err(|error| {
        let code = error.status().map(|c| c.to_string());
        match code {
            Some(code) if code.starts_with("53") => Problem::Refused,
            Some(_) => Problem::Rejected,
            None if error.is_tls() || error.is_client() => Problem::Insecure,
            None => Problem::Unreachable,
        }
    })?;
    Ok(())
}

/// A place that alerts go, without its secrets.
#[derive(FromRow)]
pub struct Destination {
    pub id: i64,
    pub kind: String,
    pub label: String,
    pub sent_at: Option<i64>,
    problem: Option<String>,
    /// How many alerts still have to go there.
    pub waiting: i64,
}

impl Destination {
    pub fn name(&self) -> &'static str {
        match self.kind.as_str() {
            "email" => "Email",
            "ntfy" => "ntfy",
            _ => "Webhook",
        }
    }

    pub fn icon(&self) -> &'static str {
        match self.kind.as_str() {
            "email" => "mail",
            "ntfy" => "bell",
            _ => "code",
        }
    }

    pub fn problem(&self) -> Option<Problem> {
        let name = self.problem.as_deref()?;
        Problem::ALL.into_iter().find(|p| p.name() == name)
    }
}

pub async fn destinations(db: &SqlitePool) -> sqlx::Result<Vec<Destination>> {
    sqlx::query_as(
        "SELECT id, kind, label, sent_at, problem, (SELECT COUNT(*) FROM alert_sends
             WHERE destination_id = alert_destinations.id) AS waiting
         FROM alert_destinations ORDER BY id",
    )
    .fetch_all(db)
    .await
}

pub async fn remove(db: &SqlitePool, id: i64) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM alert_destinations WHERE id = ?")
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

pub struct Alerter {
    db: SqlitePool,
    key: Arc<Key>,
    /// The server's address, for links.
    home: Option<String>,
    /// One at a time, so that nothing goes out twice.
    busy: Mutex<()>,
}

impl Alerter {
    pub fn new(db: SqlitePool, key: Arc<Key>, home: Option<String>) -> Self {
        Self {
            db,
            key,
            home,
            busy: Mutex::new(()),
        }
    }

    /// Looks for news and sends it, forever.
    pub async fn run(&self) {
        loop {
            if let Err(error) = self.tick(jiff::ZonedDateTime::now().datetime()).await {
                eprintln!("error: could not check for alerts: {error:#}");
            }
            tokio::time::sleep(TICK).await;
        }
    }

    pub async fn tick(&self, moment: DateTime) -> Result<()> {
        let _busy = self.busy.lock().await;
        alerts::check(&self.db, moment.date(), Tell::Everyone).await?;
        if (FIRST_HOUR..LAST_HOUR).contains(&moment.hour()) {
            self.send_waiting().await?;
        }
        Ok(())
    }

    /// Changes what people hear about. What is already so doesn't go out, or a lower limit
    /// would send a week of charges.
    pub async fn change(
        &self,
        settings: &alerts::Settings,
        today: jiff::civil::Date,
    ) -> Result<()> {
        let _busy = self.busy.lock().await;
        // First with the old ones, so that nothing they would have sent gets lost.
        alerts::check(&self.db, today, Tell::Everyone).await?;
        alerts::save_settings(&self.db, settings).await?;
        alerts::check(&self.db, today, Tell::Nobody).await?;
        Ok(())
    }

    /// Adds a destination, which hears about everything from now on.
    pub async fn add(&self, details: &Details, today: jiff::civil::Date) -> Result<i64> {
        let _busy = self.busy.lock().await;
        alerts::check(&self.db, today, Tell::Everyone).await?;
        let sealed = self.key.seal(PURPOSE, &serde_json::to_string(details)?)?;
        let id = sqlx::query_scalar(
            "INSERT INTO alert_destinations (kind, label, details, created_at)
             VALUES (?, ?, ?, ?) RETURNING id",
        )
        .bind(details.kind())
        .bind(details.label())
        .bind(sealed)
        .bind(now())
        .fetch_one(&self.db)
        .await?;
        Ok(id)
    }

    /// Sends a test. Returns nothing if there is no such destination.
    pub async fn test(&self, id: i64) -> Result<Option<Result<(), Problem>>> {
        let _busy = self.busy.lock().await;
        let sealed: Option<Vec<u8>> =
            sqlx::query_scalar("SELECT details FROM alert_destinations WHERE id = ?")
                .bind(id)
                .fetch_optional(&self.db)
                .await?;
        let Some(sealed) = sealed else {
            return Ok(None);
        };
        let result = self.deliver(&sealed, Vec::new()).await?;
        self.note(id, result).await?;
        Ok(Some(result))
    }

    async fn send_waiting(&self) -> Result<()> {
        sqlx::query(
            "DELETE FROM alert_sends WHERE alert_id IN
                 (SELECT id FROM alerts WHERE created_at < ?)",
        )
        .bind(now() - STALE_SECONDS)
        .execute(&self.db)
        .await?;
        let due: Vec<(i64, Vec<u8>)> = sqlx::query_as(
            "SELECT id, details FROM alert_destinations WHERE next_at <= ? AND id IN
                 (SELECT destination_id FROM alert_sends)",
        )
        .bind(now())
        .fetch_all(&self.db)
        .await?;
        for (id, sealed) in due {
            let waiting: Vec<Alert> = sqlx::query_as(
                "SELECT id, kind, title, body, path, created_at FROM alerts
                 JOIN alert_sends ON alert_id = id WHERE destination_id = ? ORDER BY id",
            )
            .bind(id)
            .fetch_all(&self.db)
            .await?;
            let last = waiting.last().map_or(0, |a| a.id);
            let result = self.deliver(&sealed, waiting).await?;
            if result.is_ok() {
                sqlx::query("DELETE FROM alert_sends WHERE destination_id = ? AND alert_id <= ?")
                    .bind(id)
                    .bind(last)
                    .execute(&self.db)
                    .await?;
            }
            self.note(id, result).await?;
        }
        Ok(())
    }

    async fn deliver(&self, sealed: &[u8], waiting: Vec<Alert>) -> Result<Result<(), Problem>> {
        let details = self.key.open(PURPOSE, sealed);
        let Some(details) = details.and_then(|text| serde_json::from_str::<Details>(&text).ok())
        else {
            return Ok(Err(Problem::Locked));
        };
        let home = self.home.clone();
        tokio::task::spawn_blocking(move || {
            let letter = if waiting.is_empty() {
                Letter::test()
            } else {
                Letter::new(&waiting, home.as_deref())
            };
            send(&details, &letter)
        })
        .await
        .context("could not send an alert")
    }

    /// Keeps how it went. After a problem it waits longer each time, up to six hours.
    async fn note(&self, id: i64, result: Result<(), Problem>) -> sqlx::Result<()> {
        match result {
            Ok(()) => sqlx::query(
                "UPDATE alert_destinations SET sent_at = ?, next_at = 0, failures = 0,
                     problem = NULL WHERE id = ?",
            )
            .bind(now())
            .bind(id),
            Err(problem) => sqlx::query(
                "UPDATE alert_destinations SET failures = min(failures + 1, 20), problem = ?,
                     next_at = ? + min(300 << min(failures, 10), 21600) WHERE id = ?",
            )
            .bind(problem.name())
            .bind(now())
            .bind(id),
        }
        .execute(&self.db)
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_topics() {
        let read = |text| read_topic(text).map(|(server, topic)| format!("{server} {topic}"));
        assert_eq!(
            read(" https://ntfy.sh/my-topic ").unwrap(),
            "https://ntfy.sh/ my-topic"
        );
        let nested = read("http://10.0.0.2:81/push/home_1/").unwrap();
        assert_eq!(nested, "http://10.0.0.2:81/push/ home_1");
        for bad in [
            "",
            "ntfy.sh/a",
            "https://ntfy.sh",
            "https://ntfy.sh/",
            "https://ntfy.sh/a b",
            "https://ntfy.sh/a?auth=x",
            "https://jon:secret@ntfy.sh/a",
            "ftp://ntfy.sh/a",
        ] {
            assert_eq!(read(bad), None, "{bad}");
        }
    }

    #[test]
    fn labels_leave_out_secrets() {
        let hook = Details::Webhook {
            url: "https://hooks.example/T0/secret".into(),
        };
        assert_eq!(hook.label(), "hooks.example");
        let ntfy = Details::Ntfy {
            server: "https://ntfy.sh/".into(),
            topic: "secret".into(),
            token: "tk_secret".into(),
        };
        assert_eq!(ntfy.label(), "ntfy.sh");
    }

    #[test]
    fn many_alerts_make_one_message() {
        let alert = |id| Alert {
            id,
            kind: "bill".into(),
            title: format!("Bill {id}"),
            body: "$5.00.".into(),
            path: format!("/subscriptions/{id}"),
            created_at: 0,
        };
        let all: Vec<Alert> = (1..=20).map(alert).collect();
        let one = Letter::new(&all[..1], Some("https://money.example"));
        assert_eq!(
            (one.title.as_str(), one.text.as_str()),
            ("Bill 1", "$5.00.")
        );
        assert_eq!(one.link.unwrap(), "https://money.example/subscriptions/1");
        let many = Letter::new(&all, None);
        assert_eq!(many.title, "20 alerts from Straightline");
        assert!(many.text.contains("Bill 15") && !many.text.contains("Bill 16"));
        assert!(many.text.ends_with("And 5 more."));
        assert_eq!((many.items.len(), many.link), (20, None));
    }
}
