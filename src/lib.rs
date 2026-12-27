pub mod accounts;
pub mod auth;
pub mod banner;
pub mod config;
pub mod db;
pub mod demo;
pub mod files;
pub mod household;
pub mod import;
pub mod key;
pub mod money;
pub mod ui;
pub mod web;

/// Unix seconds, UTC.
pub fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}
