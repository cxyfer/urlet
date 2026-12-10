//! Shared services: crypto, slugs, analytics, rate limiting, formatting.

pub mod admin;
pub mod audit;
pub mod auth;
pub mod branding;
pub mod captcha;
pub mod chart;
pub mod click;
pub mod clock;
pub mod cookies;
pub mod custom_theme;
pub mod domain_policy;
pub mod domains;
pub mod export;
pub mod groups;
pub mod guest_allowlist;
pub mod invite_code;
pub mod invite_quota;
pub mod invites;
pub mod limits;
pub mod metrics;
pub mod password;
pub mod public_quota;
pub mod public_urls;
pub mod ratelimit;
pub mod redirect_mode;
pub mod secret;
pub mod settings;
pub mod slug;
pub mod target;
pub mod theme;
pub mod time;
pub mod tokens;
pub mod ua;
pub mod unlock;
pub mod url_cleaning;
pub mod urls;

pub mod url_preview;

/// Check whether the configured database responds to a lightweight probe.
pub async fn ping_db(pool: &crate::db::Pool) -> bool {
    crate::db::ping(pool).await
}
