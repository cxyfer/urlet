//! Typed setting enums, field switches and editable/secret key lists.

use super::Settings;

/// Who may register.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegistrationMode {
    Open,
    Invite,
    Closed,
}

impl RegistrationMode {
    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "invite" | "invite_only" => Self::Invite,
            "closed" | "disabled" | "none" => Self::Closed,
            _ => Self::Open,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Invite => "invite",
            Self::Closed => "closed",
        }
    }

    pub fn allows_public_registration(self) -> bool {
        self == Self::Open
    }
}

/// 站台共用的 SNS 圖片政策；未知值採最嚴格模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewImagePolicy {
    None,
    Url,
    Upload,
    Both,
}

impl PreviewImagePolicy {
    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "url" => Self::Url,
            "upload" => Self::Upload,
            "both" => Self::Both,
            _ => Self::None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Url => "url",
            Self::Upload => "upload",
            Self::Both => "both",
        }
    }

    pub fn allows_url(self) -> bool {
        matches!(self, Self::Url | Self::Both)
    }

    pub fn allows_upload(self) -> bool {
        matches!(self, Self::Upload | Self::Both)
    }
}

/// Settings keys that administrators may change through the API.
pub const EDITABLE_KEYS: &[&str] = &[
    "site_name",
    "site_tagline",
    "footer_links",
    "registration_mode",
    "default_slug_length",
    "max_urls_per_user",
    "max_api_tokens_per_user",
    "max_invites_per_period",
    "invite_period",
    "default_redirect_type",
    "analytics_enabled",
    "preview_image_policy",
    "url_cleaning_enabled",
    "url_cleaning_rules",
    "click_retention_days",
    "captcha_provider",
    "captcha_site_key",
    "captcha_secret_key",
    "captcha_allowed_hostnames",
    "captcha_on_register",
    "captcha_on_login",
    "captcha_on_create",
    "theme_switching",
    "landing_clock",
    "public_create_access",
    "guest_allowlist_enabled",
    "guest_allowlist",
    "public_captcha",
    "public_rate_limit_per_ip",
    "public_rate_limit_per_ip_period",
    "public_rate_limit_global",
    "public_rate_limit_global_period",
    "public_max_urls",
    "public_allow_slug",
    "public_allow_title",
    "public_allow_tags",
    "public_allow_password",
    "public_allow_expiry",
    "public_allow_max_clicks",
    "public_allow_redirect",
    "public_allow_domain",
];

/// Who may create a short link.
///
/// The three levels are cumulative: `User` implies `Guest`, `Admin` implies
/// both. The public form on the landing page is shown to whoever the level
/// allows, so `Guest` is the only level an anonymous visitor ever sees it at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PublicCreateAccess {
    /// Anybody, signed in or not. Anonymous links belong to the Guest account.
    Guest,
    /// Signed-in accounts (the historical behaviour).
    User,
    /// Administrators only.
    Admin,
}

impl PublicCreateAccess {
    /// Parse a stored value. An unknown value falls back to the restrictive
    /// `User` level rather than silently opening the public form.
    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "guest" | "guests" | "anyone" | "public" | "anonymous" => Self::Guest,
            "admin" | "admins" | "admin_only" | "admin-only" => Self::Admin,
            _ => Self::User,
        }
    }

    /// Canonical name, as stored in the settings table.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Guest => "guest",
            Self::User => "user",
            Self::Admin => "admin",
        }
    }

    /// True when `user` (or an anonymous visitor, for `None`) may create a link.
    pub fn allows(self, user: Option<&crate::db::users::User>) -> bool {
        match self {
            Self::Guest => true,
            Self::User => user.is_some(),
            Self::Admin => user.map(|user| user.is_admin()).unwrap_or(false),
        }
    }
}

/// What the landing page reveals about the time.
///
/// The strip reports the server's own clock; which zone it prints is a
/// disclosure decision, because a zone name is a coarse location hint. This
/// setting changes the public clock and year labels — the instance's notion
/// of local time (guest quota periods, the admin page) keeps following `TZ`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LandingClock {
    /// The configured server zone; the default, and the most verifiable.
    Server,
    /// UTC, without displaying the configured server zone.
    Utc,
    /// No clock on the landing page at all.
    Off,
}

impl LandingClock {
    /// Parse a stored value. An unknown value keeps the default rather than
    /// hiding or relocating the clock by accident.
    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "utc" | "gmt" | "z" => Self::Utc,
            "off" | "none" | "hide" | "hidden" => Self::Off,
            _ => Self::Server,
        }
    }

    /// Canonical name, as stored in the settings table.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Server => "server",
            Self::Utc => "utc",
            Self::Off => "off",
        }
    }
}

/// The optional inputs the public form offers.
///
/// Only the *public* form is described here: a signed-in account always keeps
/// the full dashboard form, where the group toggles apply instead. The target
/// URL is not part of this struct because it is never optional.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PublicFields {
    pub slug: bool,
    pub title: bool,
    pub tags: bool,
    pub password: bool,
    pub expiry: bool,
    pub max_clicks: bool,
    /// Redirect mode (direct/splash) together with the splash copy.
    pub redirect: bool,
    /// Choosing a domain other than the default one.
    pub domain: bool,
}

impl PublicFields {
    /// Every optional input enabled, with the defaults in parentheses.
    pub fn from_settings(settings: &Settings) -> Self {
        Self {
            slug: settings.raw_bool("public_allow_slug", true),
            title: settings.raw_bool("public_allow_title", true),
            tags: settings.raw_bool("public_allow_tags", false),
            password: settings.raw_bool("public_allow_password", false),
            expiry: settings.raw_bool("public_allow_expiry", false),
            max_clicks: settings.raw_bool("public_allow_max_clicks", false),
            redirect: settings.raw_bool("public_allow_redirect", false),
            domain: settings.raw_bool("public_allow_domain", false),
        }
    }
}

/// Who may change their own theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeSwitching {
    All,
    AdminOnly,
}

impl ThemeSwitching {
    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            // An absent value means the default; an unknown value is treated as
            // the restrictive mode rather than silently granting switching.
            "" | "all" | "everyone" => Self::All,
            "admin" | "admins" | "admin_only" | "admin-only" => Self::AdminOnly,
            _ => Self::AdminOnly,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::AdminOnly => "admin",
        }
    }
}

/// Settings that are write only: stored, used, but never handed back out.
pub const SECRET_KEYS: &[&str] = &["captcha_secret_key"];
