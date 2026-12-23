//! Central UI style tokens and the preference entry point for future style settings.
//!
//! Fonts come from CPUI's platform defaults unless [`UiStyleConfig`] names a custom
//! family. Text sizes come from the CPUI theme scale (`title`, `heading`, body and
//! `text_sm`), and spacing is expressed through the named scale below.

use cpui::{FontSpec, Theme};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU32, Ordering};

/// Hero value in the overview stat cards; scales with the window text size.
pub const STAT_VALUE_SIZE: f32 = 27.0;

const ONE_BITS: u32 = 0x3f80_0000;
static SPACING_SCALE_BITS: AtomicU32 = AtomicU32::new(ONE_BITS);

/// Style preferences reserved for future appearance settings.
///
/// Stored in `ui-state.json`; omitted fields keep platform defaults. Font names
/// fall back to platform fonts when unavailable. `base_font_size` overrides the
/// platform body font size (11–20 px), while `spacing_scale` scales the standard
/// spacing scale (0.75–1.5×).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiStyleConfig {
    pub font_family: Option<String>,
    pub mono_font_family: Option<String>,
    pub base_font_size: Option<f32>,
    pub spacing_scale: f32,
}

impl Default for UiStyleConfig {
    fn default() -> Self {
        Self {
            font_family: None,
            mono_font_family: None,
            base_font_size: None,
            spacing_scale: 1.0,
        }
    }
}

fn clean_font_name(value: &Option<String>) -> Option<String> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(|name| name.chars().take(80).collect())
}

impl UiStyleConfig {
    /// Normalizes values loaded from preferences before they reach CPUI.
    pub fn normalized(&self) -> Self {
        let base_font_size = self
            .base_font_size
            .filter(|size| size.is_finite())
            .map(|size| size.clamp(11.0, 20.0));
        let spacing_scale = if self.spacing_scale.is_finite() {
            self.spacing_scale.clamp(0.75, 1.5)
        } else {
            1.0
        };
        Self {
            font_family: clean_font_name(&self.font_family),
            mono_font_family: clean_font_name(&self.mono_font_family),
            base_font_size,
            spacing_scale,
        }
    }

    pub fn font_spec(&self) -> Option<FontSpec> {
        clean_font_name(&self.font_family).map(|name| FontSpec::Name(name.into()))
    }

    pub fn mono_font_spec(&self) -> Option<FontSpec> {
        clean_font_name(&self.mono_font_family).map(|name| FontSpec::Name(name.into()))
    }

    /// Applies configured font sizing and spacing to the CPUI light theme.
    pub fn light_theme(&self) -> Theme {
        self.apply_theme(Theme::light())
    }

    /// Applies configured font sizing and spacing to the CPUI dark theme.
    pub fn dark_theme(&self) -> Theme {
        self.apply_theme(Theme::dark())
    }

    fn apply_theme(&self, mut theme: Theme) -> Theme {
        let style = self.normalized();
        if let Some(size) = style.base_font_size {
            theme = theme.with_font_size(size);
        }
        if (style.spacing_scale - 1.0).abs() > f32::EPSILON {
            theme.spacing = (theme.spacing * style.spacing_scale).clamp(4.0, 24.0);
        }
        theme
    }
}

/// Updates the spacing scale used by UI token helpers. Called once at startup;
/// future settings screens can call it again before repainting.
pub fn configure(style: &UiStyleConfig) {
    SPACING_SCALE_BITS.store(
        style.normalized().spacing_scale.to_bits(),
        Ordering::Relaxed,
    );
}

fn scaled(base: f32) -> f32 {
    let scale = f32::from_bits(SPACING_SCALE_BITS.load(Ordering::Relaxed));
    if (scale - 1.0).abs() <= f32::EPSILON {
        base
    } else {
        (base * scale).round()
    }
}

/// 2px: micro spacing inside compact labels.
pub fn xxs() -> f32 {
    scaled(2.0)
}

/// 4px: tight spacing inside compact controls.
pub fn xs() -> f32 {
    scaled(4.0)
}

/// 6px: small gap between icon and label or inline items.
pub fn sm() -> f32 {
    scaled(6.0)
}

/// 8px: base spacing unit, matching CPUI's default `Theme::spacing`.
pub fn md() -> f32 {
    scaled(8.0)
}

/// 12px: comfortable gap between related controls and card content.
pub fn lg() -> f32 {
    scaled(12.0)
}

/// 16px: standard card or section padding.
pub fn xl() -> f32 {
    scaled(16.0)
}

/// 20px: larger section spacing.
pub fn xxl() -> f32 {
    scaled(20.0)
}

/// 24px: page padding and outer layout spacing.
pub fn xxxl() -> f32 {
    scaled(24.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn style_config_normalizes_future_settings() {
        let style = UiStyleConfig {
            font_family: Some("  Noto Sans CJK SC  ".into()),
            mono_font_family: Some("   ".into()),
            base_font_size: Some(100.0),
            spacing_scale: 0.1,
        }
        .normalized();
        assert_eq!(style.font_family.as_deref(), Some("Noto Sans CJK SC"));
        assert_eq!(style.mono_font_family, None);
        assert_eq!(style.base_font_size, Some(20.0));
        assert_eq!(style.spacing_scale, 0.75);
        assert_eq!(UiStyleConfig::default().spacing_scale, 1.0);
    }

    #[test]
    fn style_config_applies_to_cpui_themes() {
        let style = UiStyleConfig {
            base_font_size: Some(16.0),
            spacing_scale: 1.25,
            ..UiStyleConfig::default()
        };
        let light = style.light_theme();
        let dark = style.dark_theme();
        assert_eq!(light.font_size, 16.0);
        assert_eq!(dark.font_size, 16.0);
        assert_eq!(light.spacing, 10.0);
        assert_eq!(dark.spacing, 10.0);
    }
}
