//! Slug generation and validation.

use crate::error::Result;
pub use crate::model::link::{
    is_reserved_slug as is_reserved, ValidSlug, MAX_SLUG_LEN as MAX_LEN, MIN_SLUG_LEN as MIN_LEN,
    RESERVED_SLUGS as RESERVED,
};

/// Generate a random non-reserved slug of `length` base62 characters.
pub fn generate(length: usize) -> ValidSlug {
    ValidSlug::generate(length)
}

/// True when a slug is syntactically valid and not reserved.
pub fn is_valid(slug: &str) -> bool {
    validate(slug).is_ok()
}

/// Validate and normalise a user supplied slug into a [`ValidSlug`].
pub fn validate(slug: &str) -> Result<ValidSlug> {
    ValidSlug::parse(slug)
}

/// Suggest a slug derived from a target URL host, used by the web form.
pub fn suggest_from_host(host: &str) -> String {
    let cleaned: String = host
        .trim_start_matches("www.")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(24)
        .collect();
    if cleaned.is_empty() {
        generate(7).into_string()
    } else {
        cleaned
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_slugs_have_the_right_shape() {
        for length in [4, 7, 16] {
            let slug = generate(length);
            assert_eq!(slug.len(), length);
            assert!(slug.as_str().chars().all(|c| c.is_ascii_alphanumeric()));
            assert!(is_valid(slug.as_str()), "{slug} should be valid");
        }
    }

    #[test]
    fn generated_slugs_are_not_obviously_repeating() {
        let a = generate(16);
        let b = generate(16);
        assert_ne!(a, b);
    }

    #[test]
    fn validates_custom_slugs() {
        assert_eq!(validate("  promo-2026  ").expect("valid"), "promo-2026");
        assert!(validate("under_score").is_ok());
        assert!(validate("").is_err());
        assert!(validate("with space").is_err());
        assert!(validate("with/slash").is_err());
        assert!(validate("with.dot").is_err());
        assert!(validate(&"a".repeat(MAX_LEN + 1)).is_err());
    }

    #[test]
    fn rejects_reserved_paths_case_insensitively() {
        for reserved in [
            "api",
            "APP",
            "Assets",
            "docs",
            "health",
            "metrics",
            "favicon.ico",
        ] {
            assert!(is_reserved(reserved), "{reserved} must be reserved");
            assert!(validate(reserved).is_err());
        }
        assert!(!is_reserved("apix"));
    }

    #[test]
    fn suggests_slugs_from_hosts() {
        assert_eq!(suggest_from_host("www.example.com"), "examplecom");
        // Unusable hosts still produce a valid random slug.
        let fallback = suggest_from_host("!!!");
        assert_eq!(fallback.len(), 7);
        assert!(is_valid(&fallback));
    }
}
