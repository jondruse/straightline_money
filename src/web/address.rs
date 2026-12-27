//! Where people reach this server, worked out from their own request.

use std::net::IpAddr;

use axum::http::{HeaderMap, header};

use super::is_https;
use crate::config::Config;

pub struct Address {
    /// Such as `http://192.168.1.20:8080`.
    pub url: String,
    /// Such as `192.168.1.20`.
    pub host: String,
    pub reach: Reach,
}

/// Who can open a link to this address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    ThisComputer,
    HomeNetwork,
    Unknown,
}

impl Address {
    pub fn of(config: &Config, headers: &HeaderMap) -> Self {
        let url = config.public_url.clone().unwrap_or_else(|| {
            let host = headers
                .get(header::HOST)
                .and_then(|h| h.to_str().ok())
                .unwrap_or("localhost");
            let scheme = if is_https(headers) { "https" } else { "http" };
            format!("{scheme}://{host}")
        });
        let host = host_of(&url).to_owned();
        let reach = reach_of(&host);
        Self { url, host, reach }
    }
}

fn host_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = rest.split('/').next().unwrap_or(rest);
    if let Some(v6) = authority.strip_prefix('[') {
        return v6.split(']').next().unwrap_or(v6);
    }
    authority.split(':').next().unwrap_or(authority)
}

fn reach_of(host: &str) -> Reach {
    if host == "localhost" || host.ends_with(".localhost") {
        return Reach::ThisComputer;
    }
    match host.parse() {
        Ok(IpAddr::V4(ip)) if ip.is_loopback() => Reach::ThisComputer,
        Ok(IpAddr::V6(ip)) if ip.is_loopback() => Reach::ThisComputer,
        Ok(IpAddr::V4(ip)) if ip.is_private() || ip.is_link_local() => Reach::HomeNetwork,
        Ok(IpAddr::V6(ip)) if ip.is_unique_local() || ip.is_unicast_link_local() => {
            Reach::HomeNetwork
        }
        Ok(_) => Reach::Unknown,
        // A name without a dot, or one of the endings used only at home.
        Err(_)
            if !host.contains('.')
                || [".local", ".lan", ".home", ".internal", ".home.arpa"]
                    .iter()
                    .any(|end| host.ends_with(end)) =>
        {
            Reach::HomeNetwork
        }
        Err(_) => Reach::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_host_in_an_address() {
        assert_eq!(host_of("http://192.168.1.20:8080"), "192.168.1.20");
        assert_eq!(host_of("https://money.example.com/x"), "money.example.com");
        assert_eq!(host_of("http://[fd00::1]:8080"), "fd00::1");
    }

    #[test]
    fn knows_which_addresses_stay_at_home() {
        for host in ["localhost", "127.0.0.1", "::1"] {
            assert_eq!(reach_of(host), Reach::ThisComputer, "{host}");
        }
        for host in ["192.168.1.20", "10.0.0.5", "nas", "nas.local", "fd00::1"] {
            assert_eq!(reach_of(host), Reach::HomeNetwork, "{host}");
        }
        for host in ["money.example.com", "203.0.113.9"] {
            assert_eq!(reach_of(host), Reach::Unknown, "{host}");
        }
    }
}
