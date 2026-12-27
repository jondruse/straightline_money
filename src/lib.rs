pub mod accounts;
pub mod alerts;
pub mod auth;
pub mod banner;
pub mod categories;
pub mod config;
pub mod cycles;
pub mod db;
pub mod demo;
pub mod docs;
pub mod feed;
pub mod files;
pub mod forecast;
pub mod goals;
pub mod household;
pub mod import;
pub mod income;
pub mod key;
pub mod loans;
pub mod money;
pub mod months;
pub mod nightly;
pub mod plan;
pub mod recurring;
pub mod send;
pub mod simplefin;
pub mod spending;
pub mod sync;
pub mod theme;
pub mod transactions;
pub mod transfers;
pub mod ui;
pub mod web;
pub mod worth;

/// Unix seconds, UTC.
pub fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}
