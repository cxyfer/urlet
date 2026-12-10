//! Refinement types for short-link fields (docs/RELIABILITY.md, Layer 1).
//!
//! Constructing these wrappers validates their invariants once at the boundary,
//! so downstream cleaners, allowlists and database writers cannot accidentally
//! operate on unvalidated strings or out-of-range integers.

use std::fmt;

use serde::Serialize;

use crate::error::{AppError, Result};

// -----------------------------------------------------------------------------
// ValidatedTargetUrl
// -----------------------------------------------------------------------------

/// Longest accepted target URL.
pub const MAX_TARGET_URL_LEN: usize = 2048;

/// A canonicalised `http` or `https` destination URL.
///
/// Guarantees: non-empty, ≤ [`MAX_TARGET_URL_LEN`] chars, no control characters
/// or backslashes, valid `http`/`https` scheme and non-empty host.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct ValidatedTargetUrl(String);

impl ValidatedTargetUrl {
    /// Validate and canonicalise a target URL.
    pub fn parse(raw: &str) -> Result<Self> {
        let raw = raw.trim();
        if raw.is_empty() {
            return Err(AppError::validation(
                "target_url",
                "a destination URL is required",
            ));
        }
        if raw.chars().count() > MAX_TARGET_URL_LEN {
            return Err(AppError::validation(
                "target_url",
                format!("the URL must be at most {MAX_TARGET_URL_LEN} characters"),
            ));
        }
        if raw.chars().any(char::is_control) {
            return Err(AppError::validation(
                "target_url",
                "the URL must not contain control characters",
            ));
        }
        // Browsers treat `\` as `/` in http(s) URLs, so `https://evil.example\@bank.example`
        // navigates to evil.example while an authority parser that only splits on
        // `/ ? #` reads the host as bank.example. The splash page renders that host as
        // a trust indicator, so a backslash is refused instead of being disambiguated.
        if raw.contains('\\') {
            return Err(AppError::validation(
                "target_url",
                "the URL must not contain backslashes",
            ));
        }

        let candidate = add_missing_scheme(raw);
        if candidate.chars().count() > MAX_TARGET_URL_LEN {
            return Err(AppError::validation(
                "target_url",
                format!("the URL must be at most {MAX_TARGET_URL_LEN} characters"),
            ));
        }
        let (scheme, rest) = candidate.split_once("://").ok_or_else(|| {
            AppError::validation("target_url", "the URL must be absolute (http or https)")
        })?;

        if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
            return Err(AppError::validation(
                "target_url",
                "only http and https URLs are supported",
            ));
        }

        let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
        let host = authority.rsplit('@').next().unwrap_or(authority);
        if host.is_empty() {
            return Err(AppError::validation(
                "target_url",
                "the URL is missing a host",
            ));
        }
        if host.chars().any(char::is_whitespace) {
            return Err(AppError::validation(
                "target_url",
                "the URL must not contain spaces",
            ));
        }
        let host_without_port = host.split(':').next().unwrap_or(host);
        if host_without_port.is_empty() {
            return Err(AppError::validation(
                "target_url",
                "the URL is missing a host",
            ));
        }
        let looks_like_host = host_without_port == "localhost"
            || host_without_port.parse::<std::net::IpAddr>().is_ok()
            || host_without_port.contains('.');
        if !looks_like_host {
            return Err(AppError::validation(
                "target_url",
                "the URL host must be a domain name, an IP address or localhost",
            ));
        }

        Ok(Self(format!(
            "{}://{}",
            scheme.to_ascii_lowercase(),
            lowercase_host(rest)
        )))
    }

    /// Construct from a URL produced by removing query parameters from an
    /// already-validated [`ValidatedTargetUrl`].
    pub(crate) fn from_cleaned(cleaned: String) -> Self {
        debug_assert!(
            Self::parse(&cleaned).is_ok(),
            "cleaning a validated target URL must preserve target URL validity: {cleaned:?}"
        );
        Self(cleaned)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0
    }

    /// Extract the host of this validated destination.
    pub fn host(&self) -> Option<String> {
        host_of(&self.0)
    }
}

impl AsRef<str> for ValidatedTargetUrl {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ValidatedTargetUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl PartialEq<str> for ValidatedTargetUrl {
    fn eq(&self, other: &str) -> bool {
        self.0 == other
    }
}

impl PartialEq<&str> for ValidatedTargetUrl {
    fn eq(&self, other: &&str) -> bool {
        self.0 == *other
    }
}

impl PartialEq<String> for ValidatedTargetUrl {
    fn eq(&self, other: &String) -> bool {
        self.0 == *other
    }
}

/// Prefix `https://` when the user typed a bare host.
///
/// `example.com/x` and `localhost:3000` get a scheme; `javascript:alert(1)` and
/// `data:text/html,...` do not, so the scheme check downstream rejects them.
fn add_missing_scheme(raw: &str) -> String {
    if raw.contains("://") {
        return raw.to_string();
    }
    let head = raw.split(['/', '?', '#']).next().unwrap_or(raw);
    if let Some((scheme, rest)) = head.split_once(':') {
        let looks_like_port = !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit());
        let looks_like_scheme =
            !scheme.is_empty() && scheme.chars().all(|c| c.is_ascii_alphabetic());
        if looks_like_scheme && !looks_like_port {
            return raw.to_string();
        }
    }
    format!("https://{raw}")
}

/// Lowercase only the authority component; paths are case sensitive.
///
/// `\` ends the authority too: a browser reads `https://a.example\@b.example` as
/// host `a.example` with the path `/@b.example`.
fn lowercase_host(rest: &str) -> String {
    match rest.find(['/', '\\', '?', '#']) {
        Some(index) => format!("{}{}", rest[..index].to_ascii_lowercase(), &rest[index..]),
        None => rest.to_ascii_lowercase(),
    }
}

/// Extract the host of a target URL (used for stats grouping and for the
/// destination shown on a splash page, including legacy rows).
pub fn host_of(target_url: &str) -> Option<String> {
    let rest = target_url.split_once("://")?.1;
    // Split the way a browser does, so a stored row from before the validation
    // rule still shows the host the visitor is actually sent to.
    let authority = rest.split(['/', '\\', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?;
    let host = host.split(':').next()?;
    if host.is_empty() {
        None
    } else {
        Some(host.to_ascii_lowercase())
    }
}

// -----------------------------------------------------------------------------
// ValidSlug
// -----------------------------------------------------------------------------

/// base62 alphabet used for generated slugs.
const SLUG_ALPHABET: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";

/// Longest accepted custom slug.
pub const MAX_SLUG_LEN: usize = 64;
/// Shortest accepted slug (custom or generated).
pub const MIN_SLUG_LEN: usize = 1;

/// Paths that must never be shadowed by a short link.
pub const RESERVED_SLUGS: &[&str] = &[
    "api",
    "app",
    "assets",
    "docs",
    "health",
    "healthz",
    "metrics",
    "favicon.ico",
    "favicon.svg",
    "robots.txt",
    "sitemap.xml",
    "static",
    "admin",
    "login",
    "logout",
    "register",
    "dashboard",
    "settings",
    "account",
    "urls",
    "well-known",
];

/// A validated, non-reserved short-link slug (`1..=64` ASCII `[A-Za-z0-9_-]`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct ValidSlug(String);

impl ValidSlug {
    /// Validate and normalise a user-supplied slug.
    pub fn parse(raw: &str) -> Result<Self> {
        let slug = raw.trim();
        if slug.chars().count() < MIN_SLUG_LEN {
            return Err(AppError::validation("slug", "slug must not be empty"));
        }
        if slug.chars().count() > MAX_SLUG_LEN {
            return Err(AppError::validation(
                "slug",
                format!("slug must be at most {MAX_SLUG_LEN} characters"),
            ));
        }
        if !slug
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(AppError::validation(
                "slug",
                "slug may only contain letters, digits, '-' and '_'",
            ));
        }
        if is_reserved_slug(slug) {
            return Err(AppError::validation(
                "slug",
                format!("'{slug}' is a reserved path"),
            ));
        }
        Ok(Self(slug.to_string()))
    }

    /// Generate a random non-reserved base62 slug of `length` characters.
    pub fn generate(length: usize) -> Self {
        Self::generate_with(length, &crate::model::runtime::SystemRng::new())
    }

    /// Generate a random non-reserved base62 slug using an injectable [`crate::model::RngSource`].
    pub fn generate_with(length: usize, rng: &dyn crate::model::RngSource) -> Self {
        let length = length.clamp(MIN_SLUG_LEN, MAX_SLUG_LEN);
        loop {
            let candidate: String = (0..length)
                .map(|_| SLUG_ALPHABET[rng.gen_range_usize(SLUG_ALPHABET.len())] as char)
                .collect();
            if !is_reserved_slug(&candidate) {
                debug_assert!(Self::parse(&candidate).is_ok());
                return Self(candidate);
            }
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn into_string(self) -> String {
        self.0
    }
}

impl AsRef<str> for ValidSlug {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ValidSlug {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl PartialEq<str> for ValidSlug {
    fn eq(&self, other: &str) -> bool {
        self.0 == other
    }
}

impl PartialEq<&str> for ValidSlug {
    fn eq(&self, other: &&str) -> bool {
        self.0 == *other
    }
}

impl PartialEq<String> for ValidSlug {
    fn eq(&self, other: &String) -> bool {
        self.0 == *other
    }
}

/// Case-insensitive check against the reserved list.
pub fn is_reserved_slug(slug: &str) -> bool {
    let lowered = slug.trim().to_ascii_lowercase();
    RESERVED_SLUGS.iter().any(|reserved| *reserved == lowered)
}

// -----------------------------------------------------------------------------
// RedirectType
// -----------------------------------------------------------------------------

/// Supported HTTP redirect status codes for short links.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RedirectType {
    MovedPermanently = 301,
    #[default]
    Found = 302,
    TemporaryRedirect = 307,
    PermanentRedirect = 308,
}

impl RedirectType {
    /// Validate an HTTP redirect status code (`301`, `302`, `307` or `308`).
    pub fn parse(value: i64) -> Result<Self> {
        match value {
            301 => Ok(Self::MovedPermanently),
            302 => Ok(Self::Found),
            307 => Ok(Self::TemporaryRedirect),
            308 => Ok(Self::PermanentRedirect),
            _ => Err(AppError::validation(
                "redirect_type",
                "redirect type must be 301, 302, 307 or 308",
            )),
        }
    }

    /// Decode a stored column value, falling back to `302 Found` so a manually
    /// edited database row never breaks redirects.
    pub const fn from_db(value: i64) -> Self {
        match value {
            301 => Self::MovedPermanently,
            307 => Self::TemporaryRedirect,
            308 => Self::PermanentRedirect,
            _ => Self::Found,
        }
    }

    pub const fn code(self) -> i64 {
        self as i64
    }
}

impl PartialEq<i64> for RedirectType {
    fn eq(&self, other: &i64) -> bool {
        self.code() == *other
    }
}

// -----------------------------------------------------------------------------
// RedirectMode & RedirectModePolicy
// -----------------------------------------------------------------------------

/// How a short link hands the visitor to its target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RedirectMode {
    /// Send a redirect response immediately.
    #[default]
    Direct,
    /// Render a splash page first, then go to the target.
    Splash,
}

impl RedirectMode {
    /// Every accepted value, in form order.
    pub const ALL: [Self; 2] = [Self::Direct, Self::Splash];

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "direct" => Some(Self::Direct),
            "splash" => Some(Self::Splash),
            _ => None,
        }
    }

    /// Parse a stored column value. An unknown value falls back to `direct`, so
    /// a manually edited database row can never break the redirect path.
    pub fn from_db(value: &str) -> Self {
        Self::parse(value).unwrap_or(Self::Direct)
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Splash => "splash",
        }
    }

    pub fn is_splash(self) -> bool {
        self == Self::Splash
    }

    /// Catalogue key of the short label used in the UI.
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::Direct => "url.mode.direct",
            Self::Splash => "url.mode.splash",
        }
    }
}

/// Which redirect modes a group may use for new links.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RedirectModePolicy {
    /// Only immediate redirects.
    Direct,
    /// Only the splash page.
    Splash,
    /// The member chooses per link.
    #[default]
    Choice,
}

impl RedirectModePolicy {
    pub const ALL: [Self; 3] = [Self::Choice, Self::Direct, Self::Splash];

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "direct" => Some(Self::Direct),
            "splash" => Some(Self::Splash),
            "choice" => Some(Self::Choice),
            _ => None,
        }
    }

    /// Parse a stored column value; an unknown value means `choice`, which
    /// preserves the permissive historical behaviour.
    pub fn from_db(value: &str) -> Self {
        Self::parse(value).unwrap_or(Self::Choice)
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Splash => "splash",
            Self::Choice => "choice",
        }
    }

    /// Whether `mode` may be selected under this policy.
    pub fn allows(self, mode: RedirectMode) -> bool {
        match self {
            Self::Choice => true,
            Self::Direct => mode == RedirectMode::Direct,
            Self::Splash => mode == RedirectMode::Splash,
        }
    }

    /// Mode a link gets when the create request omits `redirect_mode`.
    ///
    /// `choice` keeps the historical default (`direct`); a locked policy picks
    /// its only allowed mode instead of forcing the form to send a value.
    pub const fn default_mode(self) -> RedirectMode {
        match self {
            Self::Splash => RedirectMode::Splash,
            Self::Direct | Self::Choice => RedirectMode::Direct,
        }
    }

    /// Catalogue key of the selector label.
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::Direct => "admin.groups.redirect_mode.direct",
            Self::Splash => "admin.groups.redirect_mode.splash",
            Self::Choice => "admin.groups.redirect_mode.choice",
        }
    }
}

// -----------------------------------------------------------------------------
// SplashDelay
// -----------------------------------------------------------------------------

/// Shortest accepted splash countdown.
pub const MIN_SPLASH_DELAY: i64 = 1;
/// Longest accepted splash countdown.
pub const MAX_SPLASH_DELAY: i64 = 60;
/// Default countdown when the client does not send one.
pub const DEFAULT_SPLASH_DELAY: i64 = 5;

/// Validated splash countdown in seconds (`1..=60`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SplashDelay(u8);

impl SplashDelay {
    pub const DEFAULT: Self = Self(5);

    pub fn parse(value: i64) -> Result<Self> {
        if !(MIN_SPLASH_DELAY..=MAX_SPLASH_DELAY).contains(&value) {
            return Err(AppError::validation(
                "splash_delay_seconds",
                format!(
                    "the splash delay must be between {MIN_SPLASH_DELAY} and {MAX_SPLASH_DELAY} seconds"
                ),
            ));
        }
        Ok(Self(value as u8))
    }

    pub const fn seconds(self) -> i64 {
        self.0 as i64
    }
}

impl Default for SplashDelay {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl PartialEq<i64> for SplashDelay {
    fn eq(&self, other: &i64) -> bool {
        self.seconds() == *other
    }
}

// -----------------------------------------------------------------------------
// LinkStatus
// -----------------------------------------------------------------------------

/// Stored administrative status of a non-deleted short link (`active` or `disabled`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LinkStatus {
    #[default]
    Active,
    Disabled,
}

impl LinkStatus {
    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "active" => Ok(Self::Active),
            "disabled" => Ok(Self::Disabled),
            _ => Err(AppError::validation(
                "status",
                "status must be 'active' or 'disabled'",
            )),
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Disabled => "disabled",
        }
    }

    pub const fn is_active(self) -> bool {
        matches!(self, Self::Active)
    }

    pub const fn is_disabled(self) -> bool {
        matches!(self, Self::Disabled)
    }
}

impl fmt::Display for LinkStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for LinkStatus {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(self.as_str())
    }
}
