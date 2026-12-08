use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AppLanguage {
    #[default]
    System,
    Ko,
    En,
    Ja,
}

impl AppLanguage {
    pub const ALL: [AppLanguage; 4] = [
        AppLanguage::System,
        AppLanguage::Ko,
        AppLanguage::En,
        AppLanguage::Ja,
    ];

    pub fn index(self) -> u32 {
        match self {
            AppLanguage::System => 0,
            AppLanguage::Ko => 1,
            AppLanguage::En => 2,
            AppLanguage::Ja => 3,
        }
    }

    pub fn from_index(idx: u32) -> Self {
        match idx {
            1 => AppLanguage::Ko,
            2 => AppLanguage::En,
            3 => AppLanguage::Ja,
            _ => AppLanguage::System,
        }
    }

    pub fn resolve(self) -> ResolvedLanguage {
        match self {
            AppLanguage::Ko => ResolvedLanguage::Ko,
            AppLanguage::En => ResolvedLanguage::En,
            AppLanguage::Ja => ResolvedLanguage::Ja,
            AppLanguage::System => {
                let env_lang = std::env::var("LC_ALL")
                    .ok()
                    .filter(|s| !s.is_empty())
                    .or_else(|| std::env::var("LC_MESSAGES").ok().filter(|s| !s.is_empty()))
                    .or_else(|| std::env::var("LANG").ok())
                    .unwrap_or_else(|| "en".to_string())
                    .to_ascii_lowercase();
                if env_lang.starts_with("ko") {
                    ResolvedLanguage::Ko
                } else if env_lang.starts_with("ja") {
                    ResolvedLanguage::Ja
                } else {
                    ResolvedLanguage::En
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolvedLanguage {
    Ko,
    En,
    Ja,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiPrefs {
    #[serde(default)]
    pub language: AppLanguage,
    /// GTK / GNOME accelerator string, e.g. `<Alt>space`
    #[serde(default = "default_shortcut")]
    pub shortcut: String,
}

fn default_shortcut() -> String {
    "<Alt>space".to_string()
}

impl Default for UiPrefs {
    fn default() -> Self {
        Self {
            language: AppLanguage::System,
            shortcut: default_shortcut(),
        }
    }
}

impl UiPrefs {
    pub fn prefs_path() -> PathBuf {
        let base = dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".config")
            .join("betterindex");
        base.join("ui.toml")
    }

    pub fn load() -> Self {
        let path = Self::prefs_path();
        if let Ok(raw) = fs::read_to_string(&path) {
            if let Ok(parsed) = toml::from_str::<UiPrefs>(&raw) {
                return parsed;
            }
        }
        Self::default()
    }

    pub fn save(&self) {
        let path = Self::prefs_path();
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(rendered) = toml::to_string_pretty(self) {
            let _ = fs::write(&path, rendered);
        }
    }
}
