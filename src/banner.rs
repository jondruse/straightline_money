//! What the server prints when it starts.

use crate::config::Config;

const WIDTH: usize = 60;

pub fn start(config: &Config, setup_code: Option<&str>) -> String {
    let ready = |name: &str, path: String| format!("{name:<11}{path:<24} ready\n");
    let mut out = format!("straightline {}, no telemetry\n", env!("CARGO_PKG_VERSION"));
    out += &ready("database", config.database().display().to_string());
    out += &ready("key", config.key_file.display().to_string());
    out += &ready("backups", config.backups().display().to_string());
    out += &format!("listening on port {}\n", config.port);
    if let Some(code) = setup_code {
        let address = config
            .public_url
            .clone()
            .unwrap_or_else(|| format!("http://YOUR-SERVER:{}", config.port));
        out += "\n";
        out += &boxed(&[
            "",
            "Finish setup in your browser",
            "",
            &format!("Open        {address}"),
            &format!("Setup code  {code}"),
            "",
            "The code stops working once the first login exists.",
            "",
        ]);
    }
    out
}

fn boxed(lines: &[&str]) -> String {
    let longest = lines.iter().map(|l| l.chars().count()).max().unwrap_or(0);
    let width = WIDTH.max(longest + 6);
    let edge = "─".repeat(width);
    let mut out = format!("┌{edge}┐\n");
    for line in lines {
        out += &format!("│   {line:<inner$}│\n", inner = width - 3);
    }
    out + &format!("└{edge}┘\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> Config {
        Config {
            data_dir: "/data".into(),
            key_file: "/keys/straightline.key".into(),
            bind: "0.0.0.0".into(),
            port: 8080,
            public_url: None,
        }
    }

    #[test]
    fn first_start_shows_the_setup_code_in_a_straight_box() {
        let text = start(&config(), Some("K7QM-2FXD"));
        assert!(text.contains("database   /data/straightline.db    ready"));
        assert!(text.contains("Open        http://YOUR-SERVER:8080"));
        assert!(text.contains("Setup code  K7QM-2FXD"));
        let widths: Vec<_> = text
            .lines()
            .skip_while(|l| !l.starts_with('┌'))
            .map(|l| l.chars().count())
            .collect();
        assert_eq!(widths, vec![62; 10]);
    }

    #[test]
    fn later_starts_have_no_box() {
        assert!(!start(&config(), None).contains('┌'));
    }
}
