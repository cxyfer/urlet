//! Built-in policy rule payloads shared between the database seed layer and
//! runtime validators.

/// Compiled-in default guest destination allowlist rules.
pub const DEFAULT_GUEST_ALLOWLIST_RULES: &str = include_str!("../services/guest_allowlist.txt");

/// Compiled-in default tracking-parameter cleanup rules.
pub const BUILTIN_URL_CLEANING_RULES: &str = include_str!("../rules/url-cleaning.txt");
