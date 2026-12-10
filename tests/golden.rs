//! Zero-dependency golden/snapshot tests (docs/RELIABILITY.md, Layer 3).
//!
//! Guards the wire structure of Prometheus `/metrics`, CSV exports with formula
//! neutralization, and structural HTML markers across all six built-in themes.

mod common;

use std::time::Duration;

use axum::http::StatusCode;
use common::golden::assert_golden;
use common::{get_as, TestApp};
use serde_json::json;
use urlet::services::metrics::{DbMetricsSnapshot, Metrics, RedirectOutcome};
use urlet::services::theme;

/// Normalise dynamic timing fields (uptime, duration sum) so `/metrics` golden
/// output is 100% deterministic across machines while guarding HELP/TYPE lines,
/// label names, bucket boundaries and metric order.
fn normalise_metrics(raw: &str) -> String {
    raw.lines()
        .map(|line| {
            if line.starts_with("urlet_uptime_seconds ") {
                "urlet_uptime_seconds <NUM>".to_string()
            } else if line.starts_with("urlet_build_info{") {
                "urlet_build_info{version=\"<VERSION>\"} 1".to_string()
            } else if line.starts_with("urlet_redirect_duration_seconds_sum ") {
                "urlet_redirect_duration_seconds_sum <NUM>".to_string()
            } else {
                line.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

#[test]
fn prometheus_metrics_exposition_matches_golden() {
    let metrics = Metrics::new();
    metrics.record_redirect(RedirectOutcome::Redirect, Duration::from_micros(400));
    metrics.record_redirect(RedirectOutcome::Splash, Duration::from_millis(3));
    metrics.record_redirect(RedirectOutcome::Password, Duration::from_millis(8));
    metrics.record_redirect(RedirectOutcome::Gone, Duration::from_millis(12));
    metrics.record_redirect(RedirectOutcome::NotFound, Duration::from_millis(2));

    let rendered = metrics.render(DbMetricsSnapshot {
        up: true,
        urls_active: 12,
        urls_total: 15,
        users_total: 4,
    });
    assert_golden("metrics_exposition.txt", &normalise_metrics(&rendered));
}

#[tokio::test]
async fn csv_export_with_formula_neutralization_matches_golden() {
    let app = TestApp::spawn().await;
    let (cookie, _) = app.register("golden-csv@example.com", "password1234").await;

    let first = app
        .post_json_as(
            "/api/v1/urls",
            json!({
                "target_url": "https://example.com/a",
                "slug": "plain-link",
                "title": "Plain title",
                "tags": ["alpha", "beta"]
            }),
            &cookie,
        )
        .await;
    assert_eq!(first.status, StatusCode::CREATED);

    let second = app
        .post_json_as(
            "/api/v1/urls",
            json!({
                "target_url": "https://example.com/b",
                "slug": "formula-link",
                "title": "=CMD|' /C calc'!A0, \"quoted\"",
                "tags": ["+plus"]
            }),
            &cookie,
        )
        .await;
    assert_eq!(second.status, StatusCode::CREATED);

    let resp = app.get_as("/api/v1/urls/export?format=csv", &cookie).await;
    assert_eq!(resp.status, StatusCode::OK);

    // Replace volatile id and timestamp columns (columns 0, 14, 15) while
    // preserving every semantic column, escaping and formula prefix verbatim.
    let mut normalised_lines = Vec::new();
    for (idx, line) in resp.body.lines().enumerate() {
        if idx == 0 {
            normalised_lines.push(line.to_string());
            continue;
        }
        // Strip leading numeric id and trailing two ISO timestamps.
        let (_, rest) = line.split_once(',').expect("id column");
        let parts: Vec<&str> = rest.rsplitn(3, ',').collect();
        assert_eq!(
            parts.len(),
            3,
            "expected trailing created_at,updated_at: {line}"
        );
        normalised_lines.push(format!("<ID>,{},<TS>,<TS>", parts[2]));
    }
    let output = normalised_lines.join("\n") + "\n";
    assert_golden("urls_export.csv", &output);
}

#[tokio::test]
async fn all_six_builtin_themes_preserve_structural_landing_markers() {
    let app = TestApp::spawn().await;
    let mut summary = String::new();

    for key in theme::ALL {
        let cookie = format!("urlet_theme={}; urlet_lang=en", key.key());
        let resp = app.send(get_as("/", &cookie)).await;
        assert_eq!(resp.status, StatusCode::OK, "theme {}", key.key());
        let body = &resp.body;

        let has_lang = body.contains("<html lang=\"en\"");
        let has_app_css = body.contains("/assets/app.css") || body.contains("/assets/themes/");
        let has_login_link = body.contains("/app/login");
        let has_docs_link = body.contains("/docs");
        let has_theme_picker = body.contains("data-theme-picker") || body.contains("/app/theme/");
        let has_lang_switch = body.contains("/app/lang/");

        summary.push_str(&format!(
            "{}: lang={has_lang} css={has_app_css} login={has_login_link} docs={has_docs_link} theme_picker={has_theme_picker} lang_switch={has_lang_switch}\n",
            key.key()
        ));
    }

    assert_golden("themes_landing_markers.txt", &summary);
}
