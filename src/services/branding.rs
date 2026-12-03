//! Configurable site branding: site name, landing tagline and custom footer links.
//!
//! Values live in the `settings` table (so no schema migration is required) and
//! are read from the in-memory settings cache. The theme middleware installs a
//! [`SiteBranding`] snapshot as a task local so every themed page — including
//! error pages — renders the configured name and footer links without extra
//! queries.

use std::future::Future;

use crate::error::{AppError, Result};

/// Fallback site name when `site_name` is empty or unset.
pub const DEFAULT_SITE_NAME: &str = "urlet";

/// Maximum length of `site_name` in Unicode scalar values.
pub const MAX_SITE_NAME_CHARS: usize = 60;

/// Maximum length of `site_tagline` in Unicode scalar values.
pub const MAX_SITE_TAGLINE_CHARS: usize = 160;

/// Maximum number of custom footer links.
pub const MAX_FOOTER_LINKS: usize = 10;

/// Maximum length of a footer link label in Unicode scalar values.
pub const MAX_FOOTER_LABEL_CHARS: usize = 40;

/// Maximum length of a footer link URL in Unicode scalar values.
pub const MAX_FOOTER_URL_CHARS: usize = 300;

/// One administrator-configured link rendered in the site footer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FooterLink {
    pub label: String,
    pub url: String,
}

/// Resolved branding applied across server-rendered pages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SiteBranding {
    pub site_name: String,
    pub site_tagline: Option<String>,
    pub footer_links: Vec<FooterLink>,
}

impl Default for SiteBranding {
    fn default() -> Self {
        Self {
            site_name: DEFAULT_SITE_NAME.to_string(),
            site_tagline: None,
            footer_links: Vec::new(),
        }
    }
}

tokio::task_local! {
    static CURRENT: SiteBranding;
}

/// Run `fut` with `branding` installed as the task-local site branding.
pub async fn scope<F: Future>(branding: SiteBranding, fut: F) -> F::Output {
    CURRENT.scope(branding, fut).await
}

/// The site branding installed for the current request, or defaults outside a scope.
pub fn current() -> SiteBranding {
    CURRENT.try_with(Clone::clone).unwrap_or_default()
}

/// The configured site name for the current request, falling back to `"urlet"`.
pub fn current_site_name() -> String {
    CURRENT
        .try_with(|branding| branding.site_name.clone())
        .unwrap_or_else(|_| DEFAULT_SITE_NAME.to_string())
}

/// The custom footer links for the current request.
pub fn current_footer_links() -> Vec<FooterLink> {
    CURRENT
        .try_with(|branding| branding.footer_links.clone())
        .unwrap_or_default()
}

/// Validate and trim `site_name`.
///
/// An empty value is allowed and means the default `"urlet"` is rendered.
pub fn validate_site_name(raw: &str) -> Result<String> {
    if raw.chars().any(char::is_control) {
        return Err(AppError::validation(
            "site_name",
            "site name must not contain control characters or newlines",
        ));
    }
    let trimmed = raw.trim();
    if trimmed.chars().count() > MAX_SITE_NAME_CHARS {
        return Err(AppError::validation(
            "site_name",
            format!("site name must be at most {MAX_SITE_NAME_CHARS} characters"),
        ));
    }
    Ok(trimmed.to_string())
}

/// Validate and trim `site_tagline`.
///
/// An empty value is allowed and means the localized default landing tagline is
/// rendered.
pub fn validate_site_tagline(raw: &str) -> Result<String> {
    if raw.chars().any(char::is_control) {
        return Err(AppError::validation(
            "site_tagline",
            "site tagline must not contain control characters or newlines",
        ));
    }
    let trimmed = raw.trim();
    if trimmed.chars().count() > MAX_SITE_TAGLINE_CHARS {
        return Err(AppError::validation(
            "site_tagline",
            format!("site tagline must be at most {MAX_SITE_TAGLINE_CHARS} characters"),
        ));
    }
    Ok(trimmed.to_string())
}

/// Parse and validate `footer_links` (`Label | URL`, one per line).
///
/// Blank lines are ignored. Up to [`MAX_FOOTER_LINKS`] links are accepted; each
/// URL must parse as `http://` or `https://` with a host and no whitespace or
/// control characters.
pub fn parse_and_validate_footer_links(raw: &str) -> Result<Vec<FooterLink>> {
    let mut links = Vec::new();
    for (index, raw_line) in raw.lines().enumerate() {
        let line_no = index + 1;
        if raw_line.chars().any(char::is_control) {
            return Err(AppError::validation(
                "footer_links",
                format!("footer link line {line_no} must not contain control characters"),
            ));
        }
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if links.len() >= MAX_FOOTER_LINKS {
            return Err(AppError::validation(
                "footer_links",
                format!("at most {MAX_FOOTER_LINKS} footer links are allowed"),
            ));
        }
        let Some((raw_label, raw_url)) = line.split_once('|') else {
            return Err(AppError::validation(
                "footer_links",
                format!("footer link line {line_no} must use the format 'Label | https://...'"),
            ));
        };
        let label = raw_label.trim();
        let url_str = raw_url.trim();
        if label.is_empty() {
            return Err(AppError::validation(
                "footer_links",
                format!("footer link line {line_no} is missing a label"),
            ));
        }
        if label.chars().count() > MAX_FOOTER_LABEL_CHARS {
            return Err(AppError::validation(
                "footer_links",
                format!(
                    "footer link line {line_no} label must be at most {MAX_FOOTER_LABEL_CHARS} characters"
                ),
            ));
        }
        if url_str.is_empty() {
            return Err(AppError::validation(
                "footer_links",
                format!("footer link line {line_no} is missing a URL"),
            ));
        }
        if url_str.chars().count() > MAX_FOOTER_URL_CHARS {
            return Err(AppError::validation(
                "footer_links",
                format!(
                    "footer link line {line_no} URL must be at most {MAX_FOOTER_URL_CHARS} characters"
                ),
            ));
        }
        if url_str.chars().any(char::is_whitespace) {
            return Err(AppError::validation(
                "footer_links",
                format!("footer link line {line_no} URL must not contain whitespace"),
            ));
        }
        let lower_prefix = url_str.get(..8).unwrap_or(url_str).to_ascii_lowercase();
        if !(lower_prefix.starts_with("http://") || lower_prefix.starts_with("https://")) {
            return Err(AppError::validation(
                "footer_links",
                format!("footer link line {line_no} URL must start with http:// or https://"),
            ));
        }
        let parsed = url::Url::parse(url_str).map_err(|_| {
            AppError::validation(
                "footer_links",
                format!("footer link line {line_no} has an invalid URL"),
            )
        })?;
        if !matches!(parsed.scheme(), "http" | "https") || parsed.host().is_none() {
            return Err(AppError::validation(
                "footer_links",
                format!("footer link line {line_no} URL must use http or https with a host"),
            ));
        }
        links.push(FooterLink {
            label: label.to_string(),
            url: url_str.to_string(),
        });
    }
    Ok(links)
}

/// Validate and canonicalise `footer_links` for storage.
pub fn normalize_footer_links(raw: &str) -> Result<String> {
    let links = parse_and_validate_footer_links(raw)?;
    Ok(links
        .into_iter()
        .map(|link| format!("{} | {}", link.label, link.url))
        .collect::<Vec<_>>()
        .join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_site_name() {
        assert_eq!(validate_site_name("").expect("empty allowed"), "");
        assert_eq!(validate_site_name("   ").expect("whitespace trims"), "");
        assert_eq!(
            validate_site_name("  Acme Links  ").expect("trimmed"),
            "Acme Links"
        );
        assert_eq!(
            validate_site_name(&"a".repeat(MAX_SITE_NAME_CHARS)).expect("max chars"),
            "a".repeat(MAX_SITE_NAME_CHARS)
        );
        assert!(validate_site_name(&"a".repeat(MAX_SITE_NAME_CHARS + 1)).is_err());
        assert!(validate_site_name("Acme\nLinks").is_err());
        assert!(validate_site_name("Acme\rLinks").is_err());
        assert!(validate_site_name("Acme\x07Links").is_err());
    }

    #[test]
    fn validates_site_tagline() {
        assert_eq!(validate_site_tagline("").expect("empty allowed"), "");
        assert_eq!(
            validate_site_tagline("  Fast internal links  ").expect("trimmed"),
            "Fast internal links"
        );
        assert_eq!(
            validate_site_tagline(&"b".repeat(MAX_SITE_TAGLINE_CHARS)).expect("max chars"),
            "b".repeat(MAX_SITE_TAGLINE_CHARS)
        );
        assert!(validate_site_tagline(&"b".repeat(MAX_SITE_TAGLINE_CHARS + 1)).is_err());
        assert!(validate_site_tagline("Line 1\nLine 2").is_err());
        assert!(validate_site_tagline("Bad\x00tagline").is_err());
    }

    #[test]
    fn parses_and_validates_footer_links() {
        assert!(parse_and_validate_footer_links("")
            .expect("empty")
            .is_empty());
        assert!(parse_and_validate_footer_links("\n   \n\n")
            .expect("blank lines")
            .is_empty());

        let links = parse_and_validate_footer_links(
            "  Docs | https://example.com/docs \n\nStatus | http://status.example.com\n",
        )
        .expect("valid links");
        assert_eq!(
            links,
            vec![
                FooterLink {
                    label: "Docs".to_string(),
                    url: "https://example.com/docs".to_string(),
                },
                FooterLink {
                    label: "Status".to_string(),
                    url: "http://status.example.com".to_string(),
                },
            ]
        );
        assert_eq!(
            normalize_footer_links("Docs|https://example.com/docs\n\n").expect("norm"),
            "Docs | https://example.com/docs"
        );
    }

    #[test]
    fn rejects_invalid_footer_links() {
        for bad in [
            "MissingSeparator https://example.com",
            "| https://example.com",
            "Docs |",
            "XSS | javascript:alert(1)",
            "Data | data:text/html,<script>alert(1)</script>",
            "Mail | mailto:ops@example.com",
            "FTP | ftp://files.example.com/pub",
            "Relative | /privacy",
            "SchemelessHttp | http:example.com",
            "SchemelessHttps | https:example.com/privacy",
            "NoHost | https://",
            "Spaces | https://example.com/a b",
            "Control\x07 | https://example.com",
            &format!("{} | https://example.com", "x".repeat(41)),
            &format!("TooLong | https://example.com/{}", "a".repeat(300)),
        ] {
            assert!(
                parse_and_validate_footer_links(bad).is_err(),
                "{bad:?} must be rejected"
            );
        }

        let eleven = (0..11)
            .map(|i| format!("Link {i} | https://example.com/{i}"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(parse_and_validate_footer_links(&eleven).is_err());

        let ten = (0..10)
            .map(|i| format!("Link {i} | https://example.com/{i}"))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(
            parse_and_validate_footer_links(&ten).expect("10 ok").len(),
            10
        );
    }
}
