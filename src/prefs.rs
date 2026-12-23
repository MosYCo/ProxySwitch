use crate::ui::tokens::UiStyleConfig;
use cpui::Appearance;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Local window preferences kept outside the proxy configuration, matching the
/// former browser localStorage keys without migrating them.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UiPrefs {
    /// `system`, `light` or `dark`.
    pub appearance: String,
    pub sidebar_open: bool,
    pub last_project: Option<String>,
    pub update_auto_check: bool,
    /// Reserved style settings: fonts, base size and spacing scale.
    pub style: UiStyleConfig,
}

impl Default for UiPrefs {
    fn default() -> Self {
        Self {
            appearance: "system".into(),
            sidebar_open: true,
            last_project: None,
            update_auto_check: true,
            style: UiStyleConfig::default(),
        }
    }
}

impl UiPrefs {
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|data| serde_json::from_str(&data).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(data) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path, data);
        }
    }

    pub fn appearance(&self) -> Appearance {
        match self.appearance.as_str() {
            "light" => Appearance::Light,
            "dark" => Appearance::Dark,
            _ => Appearance::System,
        }
    }

    pub fn set_appearance(&mut self, appearance: Appearance) {
        self.appearance = match appearance {
            Appearance::Light => "light",
            Appearance::Dark => "dark",
            _ => "system",
        }
        .into();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_style_config_uses_standard_defaults() {
        let prefs: UiPrefs = serde_json::from_str(r#"{"appearance":"dark"}"#).unwrap();
        assert_eq!(prefs.style, UiStyleConfig::default());
        assert_eq!(prefs.style.spacing_scale, 1.0);
        assert_eq!(prefs.style.base_font_size, None);
    }
}
