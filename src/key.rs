use std::{fs, io::Write, path::Path};

use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};

use crate::{auth, db};

const PREFIX: &str = "slk1_";

/// The key that will encrypt bank connections. It has no `Debug`, so it can't be logged by accident.
pub struct Key(String);

impl Key {
    /// Reads the key file, or creates one on first start.
    pub fn load_or_create(path: &Path) -> Result<Self> {
        if path.exists() {
            let text = fs::read_to_string(path)
                .with_context(|| format!("could not read the key at {}", path.display()))?;
            return Self::parse(text.trim())
                .with_context(|| format!("{} does not hold a Straightline key", path.display()));
        }
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            db::create_private_dir(dir)?;
        }
        let key = Self(format!("{PREFIX}{}", auth::random_token()));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options
            .open(path)
            .with_context(|| format!("could not create the key at {}", path.display()))?;
        file.write_all(key.0.as_bytes())?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        Ok(key)
    }

    fn parse(text: &str) -> Result<Self> {
        let body = text.strip_prefix(PREFIX).context("wrong prefix")?;
        ensure!(URL_SAFE_NO_PAD.decode(body)?.len() == 32, "wrong length");
        Ok(Self(text.to_owned()))
    }

    /// For the one setup screen that shows the key.
    pub fn reveal(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_a_private_key_once_and_reads_it_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("keys/straightline.key");
        let first = Key::load_or_create(&path).unwrap();
        assert!(first.reveal().starts_with("slk1_"));
        assert_eq!(first.reveal().len(), 48);
        assert_eq!(Key::load_or_create(&path).unwrap().reveal(), first.reveal());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn refuses_a_damaged_key_instead_of_replacing_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("straightline.key");
        fs::write(&path, "slk1_short").unwrap();
        assert!(Key::load_or_create(&path).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "slk1_short");
    }
}
