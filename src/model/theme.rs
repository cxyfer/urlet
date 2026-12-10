//! Shared theme palette value types used by both persistence and service layers.

/// How a theme wants the light/dark palette handled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeAppearance {
    /// Follow the operating system and the visitor's saved preference.
    #[default]
    Auto,
    /// Force the light palette and hide the light/dark switch.
    Light,
    /// Force the dark palette and hide the light/dark switch.
    Dark,
}

impl ThemeAppearance {
    /// Parse a database or form value. Unknown values fall back to `Auto`.
    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "light" => Self::Light,
            "dark" => Self::Dark,
            _ => Self::Auto,
        }
    }

    /// Stable database, form and API value.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    /// Value written to `data-theme-lock` for the forced modes.
    pub const fn lock(self) -> &'static str {
        match self {
            Self::Auto => "",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    pub const fn is_light(self) -> bool {
        matches!(self, Self::Light)
    }

    pub const fn is_dark(self) -> bool {
        matches!(self, Self::Dark)
    }

    /// False for both forced modes: the light/dark control would be a lie.
    pub const fn allows_toggle(self) -> bool {
        matches!(self, Self::Auto)
    }
}
