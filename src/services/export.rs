//! CSV and JSON export for a user's short links and per-link click records.
//!
//! Rows are fetched in keyset-paginated batches (`id > $after_id ORDER BY id ASC LIMIT $limit`)
//! so only one batch of database rows and tag lookups is held in memory at a time, and encoded
//! directly into the output buffer without extra crate dependencies.

use std::borrow::Cow;

use serde::Serialize;

use crate::db::clicks::{self, Click};
use crate::db::urls::{self, Url};
use crate::db::{tags, Pool};
use crate::error::{AppError, Result};
use crate::state::AppState;

/// Number of rows fetched per database round-trip.
pub const BATCH_SIZE: i64 = 500;

/// Supported export wire formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Csv,
    Json,
}

impl ExportFormat {
    /// Parse the `?format=` query parameter. Omitted defaults to JSON; any
    /// unrecognised value is rejected with `400 Bad Request`.
    pub fn parse(raw: Option<&str>) -> Result<Self> {
        match raw {
            None => Ok(Self::Json),
            Some(value) => match value.trim().to_ascii_lowercase().as_str() {
                "csv" => Ok(Self::Csv),
                "json" => Ok(Self::Json),
                _ => Err(AppError::bad_request("format must be 'csv' or 'json'")),
            },
        }
    }

    pub fn content_type(self) -> &'static str {
        match self {
            Self::Csv => "text/csv; charset=utf-8",
            Self::Json => "application/json; charset=utf-8",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Json => "json",
        }
    }
}

/// Export representation of a short link. Deliberately omits `password_hash`.
#[derive(Debug, Clone, Serialize)]
pub struct UrlExportRow {
    pub id: i64,
    pub domain: String,
    pub slug: String,
    pub short_url: String,
    pub target_url: String,
    pub title: Option<String>,
    pub tags: Vec<String>,
    pub redirect_code: i64,
    pub redirect_mode: String,
    pub is_active: bool,
    pub has_password: bool,
    pub expires_at: Option<String>,
    pub max_clicks: Option<i64>,
    pub click_count: i64,
    pub created_at: String,
    pub updated_at: String,
}

impl UrlExportRow {
    pub fn from_url(url: &Url, domain: String, scheme: &str, tags: Vec<String>) -> Self {
        let short_url = format!("{scheme}://{domain}/{}", url.slug);
        Self {
            id: url.id,
            domain,
            slug: url.slug.clone(),
            short_url,
            target_url: url.target_url.clone(),
            title: url.title.clone(),
            tags,
            redirect_code: url.redirect_type,
            redirect_mode: url.redirect_mode.clone(),
            is_active: url.status == "active",
            has_password: url.has_password(),
            expires_at: url.expires_at.clone(),
            max_clicks: url.max_clicks,
            click_count: url.click_count,
            created_at: url.created_at.clone(),
            updated_at: url.updated_at.clone(),
        }
    }
}

/// Export representation of one click record. Deliberately omits IP and visitor hashes.
#[derive(Debug, Clone, Serialize)]
pub struct ClickExportRow {
    pub id: i64,
    pub clicked_at: String,
    pub referrer_host: Option<String>,
    pub country_code: Option<String>,
    pub device_type: Option<String>,
    pub browser: Option<String>,
    pub os: Option<String>,
    pub is_bot: bool,
    pub is_unique: bool,
    pub password_protected: bool,
}

impl From<&Click> for ClickExportRow {
    fn from(click: &Click) -> Self {
        Self {
            id: click.id,
            clicked_at: click.clicked_at.clone(),
            referrer_host: click.referrer_host.clone(),
            country_code: click.country_code.clone(),
            device_type: click.device_type.clone(),
            browser: click.browser.clone(),
            os: click.os.clone(),
            is_bot: click.is_bot == 1,
            is_unique: click.is_unique == 1,
            password_protected: click.password_protected == 1,
        }
    }
}

/// Neutralize spreadsheet formula injection on user-controlled text fields.
///
/// If the value (after trimming leading ASCII spaces) begins with `=`, `+`,
/// `-`, `@`, `\t`, or `\r`, prefix with a single quote `'` before RFC 4180
/// quoting.
pub fn neutralize_formula(value: &str) -> Cow<'_, str> {
    let trimmed = value.trim_start_matches(' ');
    if trimmed.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        let mut safe = String::with_capacity(value.len() + 1);
        safe.push('\'');
        safe.push_str(value);
        Cow::Owned(safe)
    } else {
        Cow::Borrowed(value)
    }
}

/// Write a single RFC 4180 CSV field to `out`.
pub fn write_csv_field(out: &mut Vec<u8>, value: &str, neutralize: bool) {
    let field = if neutralize {
        neutralize_formula(value)
    } else {
        Cow::Borrowed(value)
    };
    if field.contains([',', '"', '\r', '\n']) {
        out.push(b'"');
        for byte in field.as_bytes() {
            if *byte == b'"' {
                out.push(b'"');
            }
            out.push(*byte);
        }
        out.push(b'"');
    } else {
        out.extend_from_slice(field.as_bytes());
    }
}

/// Write a complete RFC 4180 CSV record terminated with `\r\n`.
pub fn write_csv_row(out: &mut Vec<u8>, fields: &[(&str, bool)]) {
    for (index, (value, neutralize)) in fields.iter().enumerate() {
        if index > 0 {
            out.push(b',');
        }
        write_csv_field(out, value, *neutralize);
    }
    out.extend_from_slice(b"\r\n");
}

/// Sanitize a slug for use inside a `Content-Disposition` filename.
pub fn safe_filename_slug(slug: &str, fallback_id: i64) -> String {
    let cleaned: String = slug
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '-' || *ch == '_')
        .take(64)
        .collect();
    if cleaned.is_empty() {
        fallback_id.to_string()
    } else {
        cleaned
    }
}

const URLS_CSV_HEADER: &[u8] = b"id,domain,slug,short_url,target_url,title,tags,redirect_code,redirect_mode,is_active,has_password,expires_at,max_clicks,click_count,created_at,updated_at\r\n";

const CLICKS_CSV_HEADER: &[u8] =
    b"id,clicked_at,referrer_host,country_code,device_type,browser,os,is_bot,is_unique,password_protected\r\n";

/// Export all non-deleted links owned by `user_id` in the requested format.
pub async fn export_urls(state: &AppState, user_id: i64, format: ExportFormat) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    match format {
        ExportFormat::Csv => out.extend_from_slice(URLS_CSV_HEADER),
        ExportFormat::Json => out.push(b'['),
    }

    let mut after_id = 0_i64;
    let mut first_json = true;

    loop {
        let batch = urls::list_for_user_after_id(&state.db, user_id, after_id, BATCH_SIZE).await?;
        if batch.is_empty() {
            break;
        }
        let ids: Vec<i64> = batch.iter().map(|row| row.id).collect();
        let mut tag_map = tags::for_urls(&state.db, &ids).await?;

        for url in &batch {
            after_id = url.id;
            let tag_names: Vec<String> = tag_map
                .remove(&url.id)
                .unwrap_or_default()
                .into_iter()
                .map(|tag| tag.name)
                .collect();
            let row = UrlExportRow::from_url(
                url,
                state.domain_hostname(url.domain_id),
                &state.config.base_scheme,
                tag_names,
            );
            match format {
                ExportFormat::Csv => encode_url_csv_row(&mut out, &row),
                ExportFormat::Json => {
                    if !first_json {
                        out.push(b',');
                    }
                    first_json = false;
                    serde_json::to_writer(&mut out, &row)
                        .map_err(|err| AppError::internal(format!("json export failed: {err}")))?;
                }
            }
        }

        if (batch.len() as i64) < BATCH_SIZE {
            break;
        }
    }

    if format == ExportFormat::Json {
        out.push(b']');
    }
    Ok(out)
}

/// Export all click records for a single link in the requested format.
pub async fn export_clicks(pool: &Pool, url_id: i64, format: ExportFormat) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    match format {
        ExportFormat::Csv => out.extend_from_slice(CLICKS_CSV_HEADER),
        ExportFormat::Json => out.push(b'['),
    }

    let mut after_id = 0_i64;
    let mut first_json = true;

    loop {
        let batch = clicks::list_for_url_after_id(pool, url_id, after_id, BATCH_SIZE).await?;
        if batch.is_empty() {
            break;
        }

        for click in &batch {
            after_id = click.id;
            let row = ClickExportRow::from(click);
            match format {
                ExportFormat::Csv => encode_click_csv_row(&mut out, &row),
                ExportFormat::Json => {
                    if !first_json {
                        out.push(b',');
                    }
                    first_json = false;
                    serde_json::to_writer(&mut out, &row)
                        .map_err(|err| AppError::internal(format!("json export failed: {err}")))?;
                }
            }
        }

        if (batch.len() as i64) < BATCH_SIZE {
            break;
        }
    }

    if format == ExportFormat::Json {
        out.push(b']');
    }
    Ok(out)
}

fn encode_url_csv_row(out: &mut Vec<u8>, row: &UrlExportRow) {
    let id = row.id.to_string();
    let tags_joined = row.tags.join(";");
    let redirect_code = row.redirect_code.to_string();
    let is_active = bool_str(row.is_active);
    let has_password = bool_str(row.has_password);
    let max_clicks = row
        .max_clicks
        .map(|limit| limit.to_string())
        .unwrap_or_default();
    let click_count = row.click_count.to_string();

    write_csv_row(
        out,
        &[
            (&id, false),
            (&row.domain, true),
            (&row.slug, true),
            (&row.short_url, true),
            (&row.target_url, true),
            (row.title.as_deref().unwrap_or(""), true),
            (&tags_joined, true),
            (&redirect_code, false),
            (&row.redirect_mode, false),
            (is_active, false),
            (has_password, false),
            (row.expires_at.as_deref().unwrap_or(""), false),
            (&max_clicks, false),
            (&click_count, false),
            (&row.created_at, false),
            (&row.updated_at, false),
        ],
    );
}

fn encode_click_csv_row(out: &mut Vec<u8>, row: &ClickExportRow) {
    let id = row.id.to_string();
    let is_bot = bool_str(row.is_bot);
    let is_unique = bool_str(row.is_unique);
    let password_protected = bool_str(row.password_protected);

    write_csv_row(
        out,
        &[
            (&id, false),
            (&row.clicked_at, false),
            (row.referrer_host.as_deref().unwrap_or(""), true),
            (row.country_code.as_deref().unwrap_or(""), true),
            (row.device_type.as_deref().unwrap_or(""), true),
            (row.browser.as_deref().unwrap_or(""), true),
            (row.os.as_deref().unwrap_or(""), true),
            (is_bot, false),
            (is_unique, false),
            (password_protected, false),
        ],
    );
}

fn bool_str(value: bool) -> &'static str {
    if value {
        "true"
    } else {
        "false"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_field(value: &str, neutralize: bool) -> String {
        let mut buf = Vec::new();
        write_csv_field(&mut buf, value, neutralize);
        String::from_utf8(buf).expect("valid utf-8")
    }

    #[test]
    fn parses_export_format() {
        assert_eq!(ExportFormat::parse(None).unwrap(), ExportFormat::Json);
        assert_eq!(
            ExportFormat::parse(Some("json")).unwrap(),
            ExportFormat::Json
        );
        assert_eq!(
            ExportFormat::parse(Some(" JSON ")).unwrap(),
            ExportFormat::Json
        );
        assert_eq!(ExportFormat::parse(Some("csv")).unwrap(), ExportFormat::Csv);
        assert_eq!(ExportFormat::parse(Some("CSV")).unwrap(), ExportFormat::Csv);
        assert!(ExportFormat::parse(Some("xml")).is_err());
        assert!(ExportFormat::parse(Some("")).is_err());
    }

    #[test]
    fn csv_quotes_commas_quotes_and_newlines() {
        assert_eq!(encode_field("plain", true), "plain");
        assert_eq!(encode_field("a,b", true), "\"a,b\"");
        assert_eq!(encode_field("say \"hi\"", true), "\"say \"\"hi\"\"\"");
        assert_eq!(encode_field("line1\nline2", true), "\"line1\nline2\"");
        assert_eq!(encode_field("line1\r\nline2", true), "\"line1\r\nline2\"");
        assert_eq!(encode_field("a,\"b\"\nc", true), "\"a,\"\"b\"\"\nc\"");
    }

    #[test]
    fn neutralizes_spreadsheet_formula_prefixes() {
        assert_eq!(encode_field("=SUM(A1)", true), "'=SUM(A1)");
        assert_eq!(
            encode_field("+cmd|' /C calc'!A0", true),
            "'+cmd|' /C calc'!A0"
        );
        assert_eq!(encode_field("-1+1", true), "'-1+1");
        assert_eq!(encode_field("@foo", true), "'@foo");
        assert_eq!(encode_field("\t1+1", true), "'\t1+1");
        assert_eq!(encode_field("\r1+1", true), "\"'\r1+1\"");
        assert_eq!(encode_field("   =SUM(A1)", true), "'   =SUM(A1)");
        assert_eq!(
            encode_field("=HYPERLINK(\"https://evil.example\",\"click\")", true),
            "\"'=HYPERLINK(\"\"https://evil.example\"\",\"\"click\"\")\""
        );
        // Non-formula values stay untouched.
        assert_eq!(
            encode_field("https://example.com/a=1&b+2", true),
            "https://example.com/a=1&b+2"
        );
        // When neutralization is disabled, leading `-` is left alone.
        assert_eq!(encode_field("-1", false), "-1");
    }

    #[test]
    fn sanitizes_filename_slugs() {
        assert_eq!(safe_filename_slug("my-slug_1", 42), "my-slug_1");
        assert_eq!(safe_filename_slug("../evil\"slug\r\n", 42), "evilslug");
        assert_eq!(safe_filename_slug("///", 42), "42");
    }
}
