//! Integration tests for the opt-in Prometheus `/metrics` endpoint.

mod common;

use std::path::Path;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use common::TestApp;
use serde_json::json;
use urlet::config::Config;

fn metric_value(body: &str, metric: &str) -> Option<f64> {
    body.lines()
        .find_map(|line| line.strip_prefix(metric)?.strip_prefix(' ')?.parse().ok())
}

#[tokio::test]
async fn disabled_by_default_returns_404() {
    let app = TestApp::spawn().await;
    let res = app.get("/metrics").await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn enabled_without_token_returns_prometheus_exposition() {
    let app = TestApp::spawn_with(|cfg| {
        cfg.metrics_enabled = true;
    })
    .await;

    let res = app.get("/metrics").await;
    assert_eq!(res.status, StatusCode::OK);
    let content_type = res
        .header("content-type")
        .expect("content-type header present");
    assert!(
        content_type.contains("text/plain; version=0.0.4"),
        "unexpected content-type: {content_type}"
    );
    assert_eq!(res.header("cache-control").as_deref(), Some("no-store"));

    for expected in [
        "# HELP urlet_redirects_total ",
        "# TYPE urlet_redirects_total counter",
        "# HELP urlet_redirect_duration_seconds ",
        "# TYPE urlet_redirect_duration_seconds histogram",
        "# HELP urlet_http_requests_total ",
        "# TYPE urlet_http_requests_total counter",
        "# HELP urlet_uptime_seconds ",
        "# TYPE urlet_uptime_seconds gauge",
        "# HELP urlet_click_queue_depth ",
        "# TYPE urlet_click_queue_depth gauge",
        "# HELP urlet_click_queue_dropped_total ",
        "# TYPE urlet_click_queue_dropped_total counter",
        "# HELP urlet_maintenance_last_success_timestamp_seconds ",
        "# TYPE urlet_maintenance_last_success_timestamp_seconds gauge",
        "# HELP urlet_db_up ",
        "# TYPE urlet_db_up gauge",
        "urlet_db_up 1\n",
        "# HELP urlet_urls_active ",
        "# TYPE urlet_urls_active gauge",
        "# HELP urlet_urls_total ",
        "# TYPE urlet_urls_total gauge",
        "# HELP urlet_users_total ",
        "# TYPE urlet_users_total gauge",
    ] {
        assert!(
            res.body.contains(expected),
            "missing {expected:?} in:\n{}",
            res.body
        );
    }
}

#[tokio::test]
async fn bearer_token_protects_metrics_endpoint() {
    let app = TestApp::spawn_with(|cfg| {
        cfg.metrics_enabled = true;
        cfg.metrics_token = Some("scrape-secret-token".into());
    })
    .await;

    // Missing Authorization header -> 401 with WWW-Authenticate: Bearer
    let missing = app.get("/metrics").await;
    assert_eq!(missing.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        missing.header("www-authenticate").as_deref(),
        Some("Bearer")
    );
    assert_eq!(missing.header("cache-control").as_deref(), Some("no-store"));

    // Wrong token -> 401
    let wrong = app
        .send(
            Request::builder()
                .uri("/metrics")
                .header(header::AUTHORIZATION, "Bearer wrong-token")
                .body(Body::empty())
                .expect("request"),
        )
        .await;
    assert_eq!(wrong.status, StatusCode::UNAUTHORIZED);
    assert_eq!(wrong.header("www-authenticate").as_deref(), Some("Bearer"));

    // Wrong scheme -> 401
    let wrong_scheme = app
        .send(
            Request::builder()
                .uri("/metrics")
                .header(header::AUTHORIZATION, "Basic c2NyYXBlLXNlY3JldC10b2tlbg==")
                .body(Body::empty())
                .expect("request"),
        )
        .await;
    assert_eq!(wrong_scheme.status, StatusCode::UNAUTHORIZED);

    // Valid Bearer token -> 200
    let ok = app
        .send(
            Request::builder()
                .uri("/metrics")
                .header(header::AUTHORIZATION, "Bearer scrape-secret-token")
                .body(Body::empty())
                .expect("request"),
        )
        .await;
    assert_eq!(ok.status, StatusCode::OK);
    assert!(ok.body.contains("urlet_db_up 1\n"));
}

#[tokio::test]
async fn metrics_is_host_agnostic() {
    let app = TestApp::spawn_with(|cfg| {
        cfg.metrics_enabled = true;
    })
    .await;
    app.add_domain("go.example.com", "active").await;

    for host in [
        "localhost:8080",
        "go.example.com",
        "10.0.0.42:8080",
        "urlet-internal",
    ] {
        let res = app.get_with_host("/metrics", host).await;
        assert_eq!(res.status, StatusCode::OK, "failed for host {host}");
        assert!(res.body.contains("urlet_db_up 1\n"));
    }
}

#[tokio::test]
async fn redirects_and_db_gauges_reflect_live_state() {
    let app = TestApp::spawn_with(|cfg| {
        cfg.metrics_enabled = true;
    })
    .await;

    let (cookie, _) = app.register("alice@example.com", "supersecret").await;

    // 1. Active direct link
    let res = app
        .post_json_as(
            "/api/v1/urls",
            json!({
                "target_url": "https://example.com/direct",
                "slug": "direct-one"
            }),
            &cookie,
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED);

    // 2. Active splash link
    let res = app
        .post_json_as(
            "/api/v1/urls",
            json!({
                "target_url": "https://example.com/splash",
                "slug": "splash-one",
                "redirect_mode": "splash"
            }),
            &cookie,
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED);

    // 3. Active password-protected link
    let res = app
        .post_json_as(
            "/api/v1/urls",
            json!({
                "target_url": "https://example.com/secret",
                "slug": "secret-one",
                "password": "linkpassword"
            }),
            &cookie,
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED);

    // 4. Disabled link (counts toward urls_total, not urls_active)
    let res = app
        .post_json_as(
            "/api/v1/urls",
            json!({
                "target_url": "https://example.com/disabled",
                "slug": "disabled-one"
            }),
            &cookie,
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED);
    let disabled_id = res.json()["id"].as_i64().expect("id");
    let patch = app
        .send(common::patch_json_as(
            &format!("/api/v1/urls/{disabled_id}"),
            json!({ "status": "disabled" }),
            &cookie,
        ))
        .await;
    assert_eq!(patch.status, StatusCode::OK);

    // 5. Expired link (counts toward urls_total, not urls_active)
    let res = app
        .post_json_as(
            "/api/v1/urls",
            json!({
                "target_url": "https://example.com/expired",
                "slug": "expired-one"
            }),
            &cookie,
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED);
    let expired_id = res.json()["id"].as_i64().expect("id");
    sqlx::query("UPDATE urls SET expires_at = '2000-01-01T00:00:00.000Z' WHERE id = $1")
        .bind(expired_id)
        .execute(&app.state.db)
        .await
        .expect("backdate expires_at");

    // 6. Soft-deleted link (counts toward neither)
    let res = app
        .post_json_as(
            "/api/v1/urls",
            json!({
                "target_url": "https://example.com/deleted",
                "slug": "deleted-one"
            }),
            &cookie,
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED);
    let deleted_id = res.json()["id"].as_i64().expect("id");
    let del = app
        .send(common::delete_as(
            &format!("/api/v1/urls/{deleted_id}"),
            &cookie,
        ))
        .await;
    assert_eq!(del.status, StatusCode::NO_CONTENT);

    // Exercise each redirect outcome
    assert_eq!(app.get("/direct-one").await.status, StatusCode::FOUND);
    assert_eq!(app.get("/splash-one").await.status, StatusCode::OK);
    assert_eq!(app.get("/secret-one").await.status, StatusCode::OK);
    assert_eq!(app.get("/expired-one").await.status, StatusCode::GONE);
    assert_eq!(
        app.get("/does-not-exist").await.status,
        StatusCode::NOT_FOUND
    );

    let scrape = app.get("/metrics").await;
    assert_eq!(scrape.status, StatusCode::OK);
    let body = &scrape.body;

    assert_eq!(
        metric_value(body, "urlet_redirects_total{outcome=\"redirect\"}"),
        Some(1.0)
    );
    assert_eq!(
        metric_value(body, "urlet_redirects_total{outcome=\"splash\"}"),
        Some(1.0)
    );
    assert_eq!(
        metric_value(body, "urlet_redirects_total{outcome=\"password\"}"),
        Some(1.0)
    );
    assert_eq!(
        metric_value(body, "urlet_redirects_total{outcome=\"gone\"}"),
        Some(1.0)
    );
    assert_eq!(
        metric_value(body, "urlet_redirects_total{outcome=\"not_found\"}"),
        Some(1.0)
    );
    assert_eq!(
        metric_value(body, "urlet_redirect_duration_seconds_count"),
        Some(5.0)
    );
    assert_eq!(
        metric_value(body, "urlet_redirect_duration_seconds_bucket{le=\"+Inf\"}"),
        Some(5.0)
    );

    // DB gauges: 5 non-deleted links, 3 active, 1 non-system user.
    assert_eq!(metric_value(body, "urlet_db_up"), Some(1.0));
    assert_eq!(metric_value(body, "urlet_urls_total"), Some(5.0));
    assert_eq!(metric_value(body, "urlet_urls_active"), Some(3.0));
    assert_eq!(metric_value(body, "urlet_users_total"), Some(1.0));

    // HTTP status classes were recorded across the requests above.
    assert!(
        metric_value(body, "urlet_http_requests_total{class=\"2xx\"}").unwrap_or(0.0) >= 1.0,
        "expected >= 1 2xx response:\n{body}"
    );
    assert!(
        metric_value(body, "urlet_http_requests_total{class=\"3xx\"}").unwrap_or(0.0) >= 1.0,
        "expected >= 1 3xx response:\n{body}"
    );
    assert!(
        metric_value(body, "urlet_http_requests_total{class=\"4xx\"}").unwrap_or(0.0) >= 2.0,
        "expected >= 2 4xx responses:\n{body}"
    );
}

#[tokio::test]
async fn metrics_slug_is_rejected_on_link_creation() {
    let app = TestApp::spawn().await;
    let (cookie, _) = app.register("bob@example.com", "supersecret").await;

    let res = app
        .post_json_as(
            "/api/v1/urls",
            json!({
                "target_url": "https://example.com/metrics",
                "slug": "metrics"
            }),
            &cookie,
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[test]
fn config_debug_redacts_metrics_token() {
    let mut cfg = Config::for_tests(Path::new("."));
    cfg.metrics_enabled = true;
    cfg.metrics_token = Some("very-secret-prometheus-token".into());

    let debug = format!("{cfg:?}");
    assert!(
        !debug.contains("very-secret-prometheus-token"),
        "metrics_token leaked in Debug output: {debug}"
    );
    assert!(debug.contains("metrics_enabled: true"), "{debug}");
}
