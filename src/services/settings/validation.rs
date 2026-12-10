//! Validation and canonicalisation for administrator-editable settings.

use crate::error::{AppError, Result};
use crate::services::captcha::{self, CaptchaProvider};
use crate::services::invite_quota::InvitePeriod;
use crate::services::public_quota::PublicRatePeriod;

use super::{LandingClock, RegistrationMode};

/// Validate and canonicalise a setting value.
pub(super) fn validate_value(key: &str, value: &str) -> Result<String> {
    // PostgreSQL cannot store a NUL byte in text (§6.6); no setting needs one,
    // comments in the rule lists included.
    if value.contains('\0') {
        return Err(AppError::validation(
            "value",
            "text must not contain NUL characters",
        ));
    }
    if key == "url_cleaning_rules" {
        crate::services::url_cleaning::parse_rules(value)?;
        return Ok(value.trim().to_string());
    }
    if key == "site_name" {
        return crate::services::branding::validate_site_name(value);
    }
    if key == "site_tagline" {
        return crate::services::branding::validate_site_tagline(value);
    }
    if key == "footer_links" {
        return crate::services::branding::normalize_footer_links(value);
    }
    let value = value.trim();
    let invalid = |message: &str| AppError::validation("value", message.to_string());
    match key {
        "registration_mode" => match RegistrationMode::parse(value) {
            mode @ (RegistrationMode::Open
            | RegistrationMode::Invite
            | RegistrationMode::Closed) => Ok(mode.as_str().to_string()),
        },
        "default_slug_length" => {
            let parsed: usize = value
                .parse()
                .map_err(|_| invalid("slug length must be a number"))?;
            if !(4..=16).contains(&parsed) {
                return Err(invalid("slug length must be between 4 and 16"));
            }
            Ok(parsed.to_string())
        }
        "max_urls_per_user" | "max_api_tokens_per_user" | "max_invites_per_period" => {
            let parsed: i64 = value
                .parse()
                .map_err(|_| invalid("quota must be a number"))?;
            if !(0..=1_000_000).contains(&parsed) {
                return Err(invalid(
                    "quota must be between 0 and 1000000 (0 = unlimited)",
                ));
            }
            Ok(parsed.to_string())
        }
        "invite_period" => match InvitePeriod::parse(value) {
            Some(period) => Ok(period.as_str().to_string()),
            None => Err(invalid("invite period must be day, week or month")),
        },
        "default_redirect_type" => match value.parse::<i64>() {
            Ok(code @ (301 | 302 | 307 | 308)) => Ok(code.to_string()),
            _ => Err(invalid("redirect type must be 301, 302, 307 or 308")),
        },
        "analytics_enabled" => Ok(matches!(
            value.to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
        .to_string()),
        "url_cleaning_enabled" => match value.to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => Ok("true".to_string()),
            "0" | "false" | "no" | "off" => Ok("false".to_string()),
            _ => Err(invalid("URL cleanup must be true or false")),
        },
        "preview_image_policy" => match value.to_ascii_lowercase().as_str() {
            "none" | "url" | "upload" | "both" => Ok(value.to_ascii_lowercase()),
            _ => Err(invalid(
                "preview image policy must be none, url, upload or both",
            )),
        },
        "click_retention_days" => {
            let parsed: i64 = value
                .parse()
                .map_err(|_| invalid("retention must be a number of days"))?;
            if !(0..=3650).contains(&parsed) {
                return Err(invalid("retention must be between 0 and 3650 days"));
            }
            Ok(parsed.to_string())
        }
        "captcha_provider" => {
            if !CaptchaProvider::is_known(value) {
                return Err(invalid("provider must be none, turnstile or recaptcha"));
            }
            Ok(CaptchaProvider::parse(value).as_str().to_string())
        }
        // The site key is public and may be cleared; the secret is write only
        // and is only stored when the administrator typed a new one.
        "captcha_site_key" | "captcha_secret_key" => {
            if value.chars().count() > crate::services::captcha::MAX_KEY_LEN {
                return Err(invalid("the key must be at most 200 characters"));
            }
            if value.chars().any(char::is_control) {
                return Err(invalid("the key must not contain control characters"));
            }
            Ok(value.to_string())
        }
        "captcha_allowed_hostnames" => {
            captcha::validate_allowed_hostnames(value).map_err(|message| invalid(&message))
        }
        "captcha_on_register" | "captcha_on_login" | "captcha_on_create" => Ok(matches!(
            value.to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
        .to_string()),
        "theme_switching" => match value.to_ascii_lowercase().as_str() {
            "all" => Ok("all".to_string()),
            "admin" | "admins" | "admin_only" | "admin-only" => Ok("admin".to_string()),
            _ => Err(invalid("theme switching must be 'all' or 'admin'")),
        },
        "landing_clock" => match value.trim().to_ascii_lowercase().as_str() {
            "server" | "utc" | "off" => Ok(LandingClock::parse(value).as_str().to_string()),
            _ => Err(invalid("landing clock must be server, utc or off")),
        },
        "public_create_access" => match value.to_ascii_lowercase().as_str() {
            "guest" | "guests" | "anyone" | "public" | "anonymous" => Ok("guest".to_string()),
            "user" | "users" | "member" | "members" => Ok("user".to_string()),
            "admin" | "admins" | "admin_only" | "admin-only" => Ok("admin".to_string()),
            _ => Err(invalid(
                "public creation must be allowed for 'guest', 'user' or 'admin'",
            )),
        },
        "guest_allowlist_enabled" => match value.to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => Ok("true".to_string()),
            "0" | "false" | "no" | "off" => Ok("false".to_string()),
            _ => Err(invalid("guest allowlist enabled must be true or false")),
        },
        "guest_allowlist" => crate::services::guest_allowlist::normalize(value)
            .map_err(|message| AppError::validation("guest_allowlist", message)),
        "public_captcha" => Ok(matches!(
            value.to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
        .to_string()),
        "public_rate_limit_per_ip_period" | "public_rate_limit_global_period" => {
            PublicRatePeriod::parse(&value.to_ascii_lowercase())
                .map(|period| period.as_str().to_string())
                .ok_or_else(|| {
                    invalid("the period must be 'minute', 'hour', 'day', 'week' or 'month'")
                })
        }
        // Creation budgets. 0 disables the limit; the upper bound is a
        // sanity check, not a policy.
        "public_rate_limit_per_ip" | "public_rate_limit_global" | "public_max_urls" => {
            let parsed: i64 = value
                .parse()
                .map_err(|_| invalid("the limit must be a number"))?;
            if !(0..=1_000_000).contains(&parsed) {
                return Err(invalid(
                    "the limit must be between 0 and 1000000 (0 = unlimited)",
                ));
            }
            Ok(parsed.to_string())
        }
        "public_allow_slug"
        | "public_allow_title"
        | "public_allow_tags"
        | "public_allow_password"
        | "public_allow_expiry"
        | "public_allow_max_clicks"
        | "public_allow_redirect"
        | "public_allow_domain" => Ok(matches!(
            value.to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
        .to_string()),
        _ => Err(invalid("unknown setting")),
    }
}
