//! The window's own preferences, kept in `desktop-settings.json` of codezal's home beside the sidebar's file. A
//! file of their own, so neither writer can drop what the other keeps. codezal's `config.json` is never written:
//! codezal itself leaves it alone, since rewriting it would lose the person's layout and comments.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Light, dark, or whatever the system shows.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

impl Theme {
    pub const ALL: [Theme; 3] = [Theme::Light, Theme::Dark, Theme::System];

    /// Whether the window draws dark, given what the system shows.
    pub fn dark(self, system_dark: bool) -> bool {
        match self {
            Theme::System => system_dark,
            Theme::Light => false,
            Theme::Dark => true,
        }
    }

    pub fn scheme(self) -> rune::ColorScheme {
        match self {
            Theme::System => rune::ColorScheme::System,
            Theme::Light => rune::ColorScheme::Light,
            Theme::Dark => rune::ColorScheme::Dark,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Prefs {
    pub theme: Theme,
    /// A language id (`tr`, `en`); none follows the system.
    pub language: Option<String>,
    /// Keep the computer from sleeping while a turn runs.
    pub keep_awake: bool,
    /// The home screen greets by the hour of the day.
    pub greet: bool,
    /// The home screen offers ready-made tasks under the composer.
    pub cards: bool,
    /// The models picked last, newest first, as `provider::model`, for the model list's first group.
    pub recent_models: Vec<String>,
    /// The agent new chats start on, picked last in the home screen's model list or under Connection: by its name in
    /// `agents` or the subscription's; none is Codezal's own.
    pub agent: Option<String>,
    /// The app a chat's folder opens in from its head bar, by its id; none is Finder.
    pub open_in: Option<String>,
    /// Say when a chat's turn ends or it asks for something, where the person would not see it otherwise.
    pub notify: bool,
    /// The home screen's first word was put away.
    pub welcomed: bool,
    /// Each finished turn tells its numbers under its reply: time to first output, tool calls, tokens.
    pub details: bool,
    /// A newer version is downloaded as soon as it is found, not only announced.
    pub auto_update: bool,
    /// Each turn of Codezal's agent that changed files is reviewed out of sight by a second, read-only agent.
    #[serde(default)]
    pub shadow_review: bool,
    /// The most the month's estimated cost should reach, in US dollars; none for no warning.
    #[serde(default)]
    pub monthly_budget: Option<f64>,
    /// The budget warnings given, as `<month start>:<level>:<budget>`, so each is given once.
    #[serde(default)]
    pub budget_warned: Vec<String>,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            theme: Theme::System,
            language: None,
            keep_awake: false,
            greet: true,
            cards: true,
            recent_models: Vec::new(),
            agent: None,
            open_in: None,
            notify: true,
            welcomed: false,
            details: false,
            auto_update: true,
            shadow_review: false,
            monthly_budget: None,
            budget_warned: Vec::new(),
        }
    }
}

pub fn path() -> Option<PathBuf> {
    crate::sidebar::saved::home().map(|h| h.join("desktop-settings.json"))
}

impl Prefs {
    /// What was kept; the defaults when there is no file or it cannot be read, so a damaged file costs the
    /// preferences, not the window.
    pub fn load(path: Option<&Path>) -> Prefs {
        path.and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    /// Writes it whole beside the old file and moves it over, so a crash half way leaves the old one.
    pub fn store(&self, path: Option<&Path>) -> std::io::Result<()> {
        let Some(path) = path else { return Ok(()) };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::{Prefs, Theme};

    #[test]
    fn what_is_kept_comes_back_and_missing_keys_take_their_defaults() {
        let dir = std::env::temp_dir().join(format!("czd-prefs-{}", std::process::id()));
        let path = dir.join("desktop-settings.json");
        let p = Prefs {
            theme: Theme::Dark,
            language: Some("en".into()),
            keep_awake: true,
            greet: false,
            cards: true,
            recent_models: vec!["go::glm-5.1".into()],
            agent: Some("claude".into()),
            open_in: Some("zed".into()),
            notify: false,
            welcomed: true,
            details: true,
            auto_update: false,
            shadow_review: true,
            monthly_budget: Some(25.5),
            budget_warned: vec!["2026-12-01:80:25.5".into()],
        };
        p.store(Some(&path)).unwrap();
        assert_eq!(Prefs::load(Some(&path)), p);
        std::fs::write(&path, r#"{"theme":"light"}"#).unwrap();
        let old = Prefs::load(Some(&path));
        assert_eq!(old.theme, Theme::Light);
        assert!(old.greet && old.cards && !old.keep_awake && old.recent_models.is_empty());
        assert!(
            old.notify && !old.welcomed && !old.details && old.auto_update && !old.shadow_review
        );
        assert_eq!(old.agent, None);
        std::fs::write(&path, "{ not json").unwrap();
        assert_eq!(Prefs::load(Some(&path)), Prefs::default());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_theme_overrides_the_system_unless_it_follows_it() {
        assert!(Theme::System.dark(true) && !Theme::System.dark(false));
        assert!(Theme::Dark.dark(false) && !Theme::Light.dark(true));
    }
}
