use std::{env, path::PathBuf};

use anyhow::{Context, Result, ensure};

/// Everything the server reads from its environment.
#[derive(Clone, Debug)]
pub struct Config {
    /// Holds the database and its backups.
    pub data_dir: PathBuf,
    /// Kept outside `data_dir`, so a copy of the data never carries the key with it.
    pub key_file: PathBuf,
    pub bind: String,
    pub port: u16,
    /// The address to put in invite links when a proxy hides the real one.
    pub public_url: Option<String>,
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let var = |name: &str| env::var(name).ok().filter(|v| !v.is_empty());
        let port = match var("STRAIGHTLINE_PORT") {
            Some(p) => p
                .parse()
                .with_context(|| format!("STRAIGHTLINE_PORT is not a port number: {p}"))?,
            None => 8080,
        };
        let public_url = var("STRAIGHTLINE_URL").map(|u| u.trim_end_matches('/').to_owned());
        if let Some(url) = &public_url {
            ensure!(
                url.starts_with("http://") || url.starts_with("https://"),
                "STRAIGHTLINE_URL must start with http:// or https://"
            );
        }
        Ok(Self {
            data_dir: var("STRAIGHTLINE_DATA_DIR")
                .unwrap_or_else(|| "data".into())
                .into(),
            key_file: var("STRAIGHTLINE_KEY_FILE")
                .unwrap_or_else(|| "keys/straightline.key".into())
                .into(),
            bind: var("STRAIGHTLINE_BIND").unwrap_or_else(|| "0.0.0.0".into()),
            port,
            public_url,
        })
    }

    pub fn database(&self) -> PathBuf {
        self.data_dir.join("straightline.db")
    }

    pub fn backups(&self) -> PathBuf {
        self.data_dir.join("backups")
    }
}
