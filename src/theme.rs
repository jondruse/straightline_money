//! How the app looks for one person: light or dark, and the accent color for each.

use sqlx::SqlitePool;

use crate::auth;

/// Their names in the database and in the styles, with words for people.
pub const MODES: [(&str, &str); 3] = [
    ("auto", "Same as this device"),
    ("light", "Light"),
    ("dark", "Dark"),
];
pub const ACCENTS: [(&str, &str); 5] = [
    ("gold", "Gold"),
    ("violet", "Violet"),
    ("magenta", "Magenta"),
    ("teal", "Teal"),
    ("ink", "Black and white"),
];

/// The classes for a page without a person, such as the sign-in page.
pub const USUAL: &str = "theme-auto light-violet dark-ink";

#[derive(Clone, Debug, PartialEq, Eq, sqlx::FromRow, serde::Deserialize)]
pub struct Theme {
    #[sqlx(rename = "theme")]
    pub mode: String,
    #[sqlx(rename = "light_accent")]
    pub light: String,
    #[sqlx(rename = "dark_accent")]
    pub dark: String,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            mode: "auto".into(),
            light: "violet".into(),
            dark: "ink".into(),
        }
    }
}

impl Theme {
    /// The classes that the styles know.
    pub fn classes(&self) -> String {
        format!(
            "theme-{} light-{} dark-{}",
            self.mode, self.light, self.dark
        )
    }

    /// "Same as this device", for the settings.
    pub fn words(&self) -> &'static str {
        let mode = MODES.iter().find(|(name, _)| *name == self.mode);
        mode.map_or("", |(_, words)| words)
    }

    /// The color for the bar of a browser. Nothing if it follows the device.
    pub fn bar_color(&self) -> Option<&'static str> {
        match self.mode.as_str() {
            "light" => Some("#f6f7f8"),
            "dark" => Some("#131517"),
            _ => None,
        }
    }

    fn is_known(&self) -> bool {
        let has = |all: &[(&str, &str)], name: &str| all.iter().any(|(known, _)| *known == name);
        has(&MODES, &self.mode) && has(&ACCENTS, &self.light) && has(&ACCENTS, &self.dark)
    }
}

/// What the person with this session chose.
pub async fn of_session(db: &SqlitePool, token: &str) -> sqlx::Result<Theme> {
    let found = sqlx::query_as(
        "SELECT theme, light_accent, dark_accent FROM users
         JOIN sessions ON sessions.user_id = users.id WHERE sessions.token_hash = ?",
    )
    .bind(auth::session_hash(token))
    .fetch_optional(db)
    .await?;
    Ok(found.unwrap_or_default())
}

/// Saves what a person chose. Whether all of it was known.
pub async fn choose(db: &SqlitePool, user: i64, theme: &Theme) -> sqlx::Result<bool> {
    if !theme.is_known() {
        return Ok(false);
    }
    sqlx::query("UPDATE users SET theme = ?, light_accent = ?, dark_accent = ? WHERE id = ?")
        .bind(&theme.mode)
        .bind(&theme.light)
        .bind(&theme.dark)
        .bind(user)
        .execute(db)
        .await?;
    Ok(true)
}
