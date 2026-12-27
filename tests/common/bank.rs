//! A fake SimpleFIN server. Every bank, account and transaction in it is made up.

use std::sync::{Arc, Mutex};

use axum::{
    Router,
    extract::{Path, RawQuery, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use base64::prelude::{BASE64_STANDARD, Engine};
use serde_json::{Value, json};

pub const USER: &str = "made-up-user";
/// Has characters that are encoded in a link.
pub const PASSWORD: &str = "s3cret/pass+word";
const PASSWORD_IN_LINK: &str = "s3cret%2Fpass%2Bword";

pub struct Inside {
    pub accounts: Vec<Value>,
    pub connections: Vec<Value>,
    pub errors: Vec<Value>,
    /// Sent instead of data.
    pub status: Option<u16>,
    pub body: Option<String>,
    pub claimed: Vec<String>,
    /// The query of every request for data.
    pub requests: Vec<String>,
    /// Leaves out what is older than the request asks for, as real servers do.
    pub obeys_start: bool,
}

#[derive(Clone)]
pub struct Bank {
    pub address: String,
    pub inside: Arc<Mutex<Inside>>,
}

impl Bank {
    pub async fn open() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bank = Self {
            address: listener.local_addr().unwrap().to_string(),
            inside: Arc::new(Mutex::new(Inside {
                accounts: Vec::new(),
                connections: Vec::new(),
                errors: Vec::new(),
                status: None,
                body: None,
                claimed: Vec::new(),
                requests: Vec::new(),
                obeys_start: true,
            })),
        };
        let router = Router::new()
            .route("/simplefin/claim/{code}", post(claim))
            .route("/simplefin/accounts", get(accounts))
            .with_state(bank.clone());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        bank
    }

    pub fn token(&self, code: &str) -> String {
        BASE64_STANDARD.encode(format!("http://{}/simplefin/claim/{code}", self.address))
    }

    pub fn change<T>(&self, change: impl FnOnce(&mut Inside) -> T) -> T {
        change(&mut self.inside.lock().unwrap())
    }

    pub fn add_bank(&self, id: &str, name: &str) {
        self.change(|i| {
            i.connections.push(json!({
                "conn_id": id, "name": name, "org_id": format!("ORG-{id}"),
                "sfin_url": "https://sfin.example"
            }))
        });
    }

    pub fn add_account(&self, bank: &str, id: &str, name: &str, balance: &str) {
        self.change(|i| {
            i.accounts.push(json!({
                "id": id, "name": name, "conn_id": bank, "currency": "USD", "balance": balance,
                "balance-date": straightline::now(), "transactions": []
            }))
        });
    }

    /// Replaces an account's transactions.
    pub fn set(&self, account: &str, transactions: Vec<Value>) {
        self.change(|i| {
            let mut all = i.accounts.iter_mut();
            let account = all.find(|a| a["id"] == account).expect("no such account");
            account["transactions"] = Value::Array(transactions);
        });
    }

    pub fn requests(&self) -> usize {
        self.change(|i| i.requests.len())
    }
}

/// A transaction that posted some days ago, at noon UTC like most banks send.
pub fn posted(id: &str, days_ago: i64, amount: &str, description: &str) -> Value {
    let day = straightline::now() / 86_400 - days_ago;
    json!({
        "id": id, "posted": day * 86_400 + 43_200 - 1, "amount": amount,
        "description": description
    })
}

pub fn pending(id: &str, amount: &str, description: &str) -> Value {
    json!({
        "id": id, "posted": 0, "transacted_at": straightline::now() - 3600, "amount": amount,
        "description": description, "pending": true
    })
}

/// A number in a query.
pub fn number(query: &str, name: &str) -> Option<i64> {
    let mut parts = query.split('&').filter_map(|p| p.split_once('='));
    parts.find(|(n, _)| *n == name)?.1.parse().ok()
}

async fn claim(State(bank): State<Bank>, Path(code): Path<String>) -> (StatusCode, String) {
    bank.change(|i| {
        if code == "down" {
            return (StatusCode::BAD_GATEWAY, String::new());
        }
        if i.claimed.contains(&code) {
            return (StatusCode::FORBIDDEN, "Forbidden".into());
        }
        i.claimed.push(code);
        let link = format!(
            "http://{USER}:{PASSWORD_IN_LINK}@{}/simplefin",
            bank.address
        );
        (StatusCode::OK, link)
    })
}

async fn accounts(
    State(bank): State<Bank>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> (StatusCode, String) {
    let sign_in = BASE64_STANDARD.encode(format!("{USER}:{PASSWORD}"));
    let is_in = headers
        .get("authorization")
        .is_some_and(|v| v.as_bytes() == format!("Basic {sign_in}").as_bytes());
    bank.change(|i| {
        let query = query.unwrap_or_default();
        i.requests.push(query.clone());
        if !is_in {
            return (StatusCode::FORBIDDEN, String::new());
        }
        if let Some(status) = i.status {
            return (StatusCode::from_u16(status).unwrap(), String::new());
        }
        if let Some(body) = &i.body {
            return (StatusCode::OK, body.clone());
        }
        let mut accounts = i.accounts.clone();
        let mut errors = i.errors.clone();
        if i.obeys_start {
            let start = number(&query, "start-date").unwrap_or(0);
            let end = number(&query, "end-date").unwrap_or(i64::MAX);
            for account in &mut accounts {
                let all = account["transactions"].as_array_mut().unwrap();
                all.retain(|t| {
                    let posted = t["posted"].as_i64().unwrap();
                    posted == 0 || (start..end).contains(&posted)
                });
            }
            if end.min(straightline::now()) - start > 44 * 86_400 + 3600 {
                // The real one says this too, somewhere between 44 and 45 days.
                let warning = "Requested date range exceeds recommended range of 45 days.";
                errors.push(json!({"code": "gen.", "msg": warning}));
            }
        }
        let set = json!({
            "errlist": errors, "connections": i.connections, "accounts": accounts
        });
        (StatusCode::OK, set.to_string())
    })
}
