//! Integration tests for CSV and JSON export of short links and click records.

mod common;

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use common::{delete_as, TestApp};
use serde_json::{json, Value};

fn bearer_get(uri: &str, token: &str) -> Request<Body> {
    Request::builder()
        .method(Method::GET)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap()
}

async fn wait_for_clicks(app: &TestApp, url_id: i64, expected: i64) {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        let count = urlet::db::clicks::count_for_url(&app.state.db, url_id)
            .await
            .expect("count clicks");
        if count >= expected {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "expected {expected} clicks for url {url_id}, got {count}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn export_requires_authentication_and_validates_format() {
    let app = TestApp::spawn().await;

    assert_eq!(
        app.get("/api/v1/urls/export").await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        app.get("/api/v1/urls/1/clicks/export").await.status,
        StatusCode::UNAUTHORIZED
    );

    let (cookie, _) = app.register("alice@example.com", "correct horse").await;

    assert_eq!(
        app.get_as("/api/v1/urls/export?format=xml", &cookie)
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        app.get_as("/api/v1/urls/export?format=", &cookie)
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        app.get_as("/api/v1/urls/1/clicks/export?format=yaml", &cookie)
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn empty_exports_return_valid_json_array_and_csv_header() {
    let app = TestApp::spawn().await;
    let (cookie, _) = app.register("empty@example.com", "correct horse").await;

    let json_res = app.get_as("/api/v1/urls/export", &cookie).await;
    assert_eq!(json_res.status, StatusCode::OK);
    assert_eq!(
        json_res.header("content-type").as_deref(),
        Some("application/json; charset=utf-8")
    );
    assert_eq!(
        json_res.header("content-disposition").as_deref(),
        Some("attachment; filename=\"urlet-urls.json\"")
    );
    assert_eq!(
        json_res.header("cache-control").as_deref(),
        Some("no-store")
    );
    assert_eq!(json_res.body, "[]");

    let csv_res = app.get_as("/api/v1/urls/export?format=csv", &cookie).await;
    assert_eq!(csv_res.status, StatusCode::OK);
    assert_eq!(
        csv_res.header("content-type").as_deref(),
        Some("text/csv; charset=utf-8")
    );
    assert_eq!(
        csv_res.header("content-disposition").as_deref(),
        Some("attachment; filename=\"urlet-urls.csv\"")
    );
    assert_eq!(csv_res.header("cache-control").as_deref(), Some("no-store"));
    assert_eq!(
        csv_res.body,
        "id,domain,slug,short_url,target_url,title,tags,redirect_code,redirect_mode,is_active,has_password,expires_at,max_clicks,click_count,created_at,updated_at\r\n"
    );

    // Create a link with zero clicks and export its clicks.
    let created = app
        .post_json_as(
            "/api/v1/urls",
            json!({
                "target_url": "https://example.com/no-clicks",
                "slug": "no-clicks"
            }),
            &cookie,
        )
        .await;
    assert_eq!(created.status, StatusCode::CREATED);
    let url_id = created.json()["id"].as_i64().unwrap();

    let clicks_json = app
        .get_as(&format!("/api/v1/urls/{url_id}/clicks/export"), &cookie)
        .await;
    assert_eq!(clicks_json.status, StatusCode::OK);
    assert_eq!(
        clicks_json.header("content-disposition").as_deref(),
        Some("attachment; filename=\"urlet-clicks-no-clicks.json\"")
    );
    assert_eq!(
        clicks_json.header("cache-control").as_deref(),
        Some("no-store")
    );
    assert_eq!(clicks_json.body, "[]");

    let clicks_csv = app
        .get_as(
            &format!("/api/v1/urls/{url_id}/clicks/export?format=csv"),
            &cookie,
        )
        .await;
    assert_eq!(clicks_csv.status, StatusCode::OK);
    assert_eq!(
        clicks_csv.header("content-disposition").as_deref(),
        Some("attachment; filename=\"urlet-clicks-no-clicks.csv\"")
    );
    assert_eq!(
        clicks_csv.header("cache-control").as_deref(),
        Some("no-store")
    );
    assert_eq!(
        clicks_csv.body,
        "id,clicked_at,referrer_host,country_code,device_type,browser,os,is_bot,is_unique,password_protected\r\n"
    );
}

#[tokio::test]
async fn urls_export_respects_ownership_excludes_deleted_and_neutralizes_csv() {
    let app = TestApp::spawn().await;
    let (alice, _) = app.register("alice@example.com", "correct horse").await;
    let (bob, _) = app.register("bob@example.com", "correct horse").await;

    // Alice creates a link with tags, password, and a formula-like title.
    let first = app
        .post_json_as(
            "/api/v1/urls",
            json!({
                "target_url": "https://example.com/a",
                "slug": "alpha",
                "title": "=SUM(A1), \"quote\"",
                "tags": ["news", "promo"],
                "password": "secret-password"
            }),
            &alice,
        )
        .await;
    assert_eq!(first.status, StatusCode::CREATED);

    // Alice creates a second link and soft-deletes it.
    let deleted = app
        .post_json_as(
            "/api/v1/urls",
            json!({
                "target_url": "https://example.com/deleted",
                "slug": "gone"
            }),
            &alice,
        )
        .await;
    assert_eq!(deleted.status, StatusCode::CREATED);
    let deleted_id = deleted.json()["id"].as_i64().unwrap();
    let del_res = app
        .send(delete_as(&format!("/api/v1/urls/{deleted_id}"), &alice))
        .await;
    assert_eq!(del_res.status, StatusCode::NO_CONTENT);

    // Bob creates his own link.
    let bobs = app
        .post_json_as(
            "/api/v1/urls",
            json!({
                "target_url": "https://example.com/bob",
                "slug": "bobs-link"
            }),
            &bob,
        )
        .await;
    assert_eq!(bobs.status, StatusCode::CREATED);

    // Create an API token for Alice so we test both cookie and Bearer auth.
    let token_res = app
        .post_json_as("/api/v1/tokens", json!({ "name": "export-ci" }), &alice)
        .await;
    assert_eq!(token_res.status, StatusCode::CREATED);
    let token = token_res.json()["token"].as_str().unwrap().to_string();

    // JSON export via Bearer token.
    let json_res = app
        .send(bearer_get("/api/v1/urls/export?format=json", &token))
        .await;
    assert_eq!(json_res.status, StatusCode::OK);
    let raw_json = &json_res.body;
    assert!(!raw_json.contains("password_hash"));
    assert!(!raw_json.contains("secret-password"));
    assert!(!raw_json.contains("bobs-link"));
    assert!(!raw_json.contains("gone"));

    let rows: Vec<Value> = serde_json::from_str(raw_json).expect("valid json array");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["slug"], "alpha");
    assert_eq!(rows[0]["target_url"], "https://example.com/a");
    assert_eq!(rows[0]["title"], "=SUM(A1), \"quote\"");
    assert_eq!(rows[0]["tags"], json!(["news", "promo"]));
    assert_eq!(rows[0]["has_password"], true);
    assert_eq!(rows[0]["is_active"], true);

    // CSV export via session cookie.
    let csv_res = app.get_as("/api/v1/urls/export?format=csv", &alice).await;
    assert_eq!(csv_res.status, StatusCode::OK);
    let csv_text = &csv_res.body;
    assert!(!csv_text.contains("password_hash"));
    assert!(!csv_text.contains("secret-password"));
    assert!(!csv_text.contains("bobs-link"));
    assert!(!csv_text.contains("gone"));
    let lines: Vec<&str> = csv_text.split("\r\n").filter(|l| !l.is_empty()).collect();
    assert_eq!(lines.len(), 2);
    // Title must be formula-neutralized with leading `'` and RFC 4180 quoted.
    assert!(
        lines[1].contains("\"'=SUM(A1), \"\"quote\"\"\""),
        "unexpected CSV row: {}",
        lines[1]
    );
    // Tags must be semicolon-separated.
    assert!(
        lines[1].contains(",news;promo,"),
        "tags missing: {}",
        lines[1]
    );
}

#[tokio::test]
async fn clicks_export_enforces_ownership_and_exports_records() {
    let app = TestApp::spawn().await;
    let (alice, _) = app.register("alice@example.com", "correct horse").await;
    let (bob, _) = app.register("bob@example.com", "correct horse").await;

    let created = app
        .post_json_as(
            "/api/v1/urls",
            json!({
                "target_url": "https://example.com/tracked",
                "slug": "tracked"
            }),
            &alice,
        )
        .await;
    assert_eq!(created.status, StatusCode::CREATED);
    let url_id = created.json()["id"].as_i64().unwrap();

    // Generate two clicks via the real redirect route.
    let click1 = Request::builder()
        .method(Method::GET)
        .uri("/tracked")
        .header(header::REFERER, "https://news.example.com/story")
        .header(
            header::USER_AGENT,
            "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 Chrome/120.0.0.0 Safari/537.36",
        )
        .body(Body::empty())
        .unwrap();
    assert_eq!(app.send(click1).await.status, StatusCode::FOUND);

    let click2 = Request::builder()
        .method(Method::GET)
        .uri("/tracked")
        .header(header::USER_AGENT, "curl/8.5.0")
        .body(Body::empty())
        .unwrap();
    assert_eq!(app.send(click2).await.status, StatusCode::FOUND);
    wait_for_clicks(&app, url_id, 2).await;

    // Bob cannot export Alice's clicks.
    assert_eq!(
        app.get_as(&format!("/api/v1/urls/{url_id}/clicks/export"), &bob)
            .await
            .status,
        StatusCode::NOT_FOUND
    );

    // Alice creates an API token and exports JSON via Bearer.
    let token_res = app
        .post_json_as("/api/v1/tokens", json!({ "name": "clicks-ci" }), &alice)
        .await;
    let token = token_res.json()["token"].as_str().unwrap().to_string();

    let json_res = app
        .send(bearer_get(
            &format!("/api/v1/urls/{url_id}/clicks/export?format=json"),
            &token,
        ))
        .await;
    assert_eq!(json_res.status, StatusCode::OK);
    let raw = &json_res.body;
    assert!(!raw.contains("ip_hash"));
    assert!(!raw.contains("visitor_hash"));
    let rows: Vec<Value> = serde_json::from_str(raw).expect("valid json array");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["referrer_host"], "news.example.com");
    assert_eq!(rows[0]["is_bot"], false);
    assert_eq!(rows[1]["is_bot"], true);

    // Alice exports CSV via cookie.
    let csv_res = app
        .get_as(
            &format!("/api/v1/urls/{url_id}/clicks/export?format=csv"),
            &alice,
        )
        .await;
    assert_eq!(csv_res.status, StatusCode::OK);
    let lines: Vec<&str> = csv_res
        .body
        .split("\r\n")
        .filter(|l| !l.is_empty())
        .collect();
    assert_eq!(lines.len(), 3);
    assert!(lines[1].contains("news.example.com"));

    // Soft-deleting the link makes its click export return 404.
    assert_eq!(
        app.send(delete_as(&format!("/api/v1/urls/{url_id}"), &alice))
            .await
            .status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        app.get_as(&format!("/api/v1/urls/{url_id}/clicks/export"), &alice)
            .await
            .status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn ui_renders_export_links_across_all_six_themes() {
    let app = TestApp::spawn().await;
    let (cookie, _) = app.register("ui@example.com", "correct horse").await;

    let created = app
        .post_json_as(
            "/api/v1/urls",
            json!({
                "target_url": "https://example.com/themed",
                "slug": "themed"
            }),
            &cookie,
        )
        .await;
    assert_eq!(created.status, StatusCode::CREATED);
    let url_id = created.json()["id"].as_i64().unwrap();

    for theme in ["verdant", "aurora", "paper", "signal", "gilded", "swiss"] {
        let themed_cookie = format!("{cookie}; urlet_theme={theme}");

        let dash = app.get_as("/app", &themed_cookie).await;
        assert_eq!(dash.status, StatusCode::OK, "dashboard failed for {theme}");
        let dash_html = &dash.body;
        assert!(
            dash_html.contains("/api/v1/urls/export?format=csv"),
            "dashboard missing CSV export link in {theme}"
        );
        assert!(
            dash_html.contains("/api/v1/urls/export?format=json"),
            "dashboard missing JSON export link in {theme}"
        );

        let detail = app
            .get_as(&format!("/app/urls/{url_id}"), &themed_cookie)
            .await;
        assert_eq!(detail.status, StatusCode::OK, "detail failed for {theme}");
        let detail_html = &detail.body;
        assert!(
            detail_html.contains(&format!("/api/v1/urls/{url_id}/clicks/export?format=csv")),
            "detail missing CSV export link in {theme}"
        );
        assert!(
            detail_html.contains(&format!("/api/v1/urls/{url_id}/clicks/export?format=json")),
            "detail missing JSON export link in {theme}"
        );
    }
}
