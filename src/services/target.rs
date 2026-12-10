//! Target URL validation.
//!
//! Only `http` and `https` targets are accepted. This is what keeps the
//! redirector from becoming an open redirector for `javascript:`, `data:` or
//! `file:` payloads. Validation returns [`ValidatedTargetUrl`] so downstream
//! cleaners, allowlists and DB writers enforce validation at compile time.

use crate::error::Result;
pub use crate::model::link::{host_of, ValidatedTargetUrl, MAX_TARGET_URL_LEN as MAX_LEN};

/// Validate and canonicalise a target URL into a [`ValidatedTargetUrl`].
pub fn validate(raw: &str) -> Result<ValidatedTargetUrl> {
    ValidatedTargetUrl::parse(raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_http_and_https() {
        assert_eq!(
            validate("https://example.com/a?b=1").expect("valid"),
            "https://example.com/a?b=1"
        );
        assert_eq!(
            validate("http://example.com").expect("valid"),
            "http://example.com"
        );
    }

    #[test]
    fn adds_https_to_bare_hosts() {
        assert_eq!(
            validate("example.com/path").expect("valid"),
            "https://example.com/path"
        );
        assert_eq!(
            validate("localhost:3000").expect("valid"),
            "https://localhost:3000"
        );
        assert_eq!(
            validate("127.0.0.1/x").expect("valid"),
            "https://127.0.0.1/x"
        );
        assert_eq!(
            validate("example.com:8443/a").expect("valid"),
            "https://example.com:8443/a"
        );
    }

    #[test]
    fn lowercases_only_the_host() {
        assert_eq!(
            validate("HTTPS://Example.COM/CaseSensitive").expect("valid"),
            "https://example.com/CaseSensitive"
        );
    }

    #[test]
    fn rejects_dangerous_schemes() {
        for target in [
            "javascript:alert(1)",
            "data:text/html;base64,PHNjcmlwdD4=",
            "file:///etc/passwd",
            "ftp://example.com/x",
            "mailto:someone@example.com",
        ] {
            assert!(validate(target).is_err(), "{target} must be rejected");
        }
    }

    #[test]
    fn rejects_malformed_urls() {
        assert!(validate("").is_err());
        assert!(validate("   ").is_err());
        assert!(validate("https://").is_err());
        assert!(validate("https://exa mple.com").is_err());
        assert!(validate(&format!("https://example.com/{}", "a".repeat(MAX_LEN))).is_err());
        // Scheme-less input whose canonical `https://...` form exceeds MAX_LEN
        // must also be rejected so canonicalised URLs always re-parse cleanly.
        let bare_prefix = "example.com/";
        let too_long_bare = format!("{bare_prefix}{}", "a".repeat(MAX_LEN - bare_prefix.len()));
        assert_eq!(too_long_bare.chars().count(), MAX_LEN);
        assert!(validate(&too_long_bare).is_err());

        let exact_bare = format!(
            "{bare_prefix}{}",
            "a".repeat(MAX_LEN - "https://".len() - bare_prefix.len())
        );
        let validated = validate(&exact_bare).expect("canonical length equals MAX_LEN");
        assert_eq!(validated.as_str().chars().count(), MAX_LEN);
        assert_eq!(validate(validated.as_str()).expect("idempotent"), validated);
    }

    #[test]
    fn rejects_backslashes_that_hide_the_real_host() {
        // A browser navigates to evil.example here, because `\` ends the
        // authority just like `/`; the splash page must not be able to claim
        // bank.example as the destination.
        for target in [
            "https://evil.example\\@bank.example",
            "https://evil.example\\bank.example/x",
            "https://bank.example/\\evil.example",
        ] {
            assert!(validate(target).is_err(), "{target} must be rejected");
        }
    }

    #[test]
    fn extracts_hosts() {
        assert_eq!(
            host_of("https://Example.com:8443/a").as_deref(),
            Some("example.com")
        );
        assert_eq!(host_of("not-a-url"), None);
        // Legacy rows stored before the backslash rule still display the host
        // the browser will actually visit.
        assert_eq!(
            host_of("https://evil.example\\@bank.example").as_deref(),
            Some("evil.example")
        );
    }
}
