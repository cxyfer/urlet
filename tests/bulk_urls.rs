//! Integration tests for batch link creation (`POST /api/v1/urls/batch`) and
//! bulk actions (`POST /api/v1/urls/bulk` and `POST /app/urls/bulk`).

mod common;

use axum::http::{header, StatusCode};
use common::{get_as, patch_json_as, post_form_as, post_json, with_bearer, TestApp};
use serde_json::json;

async fn create_link(app: &TestApp, cookie: &str, target: &str, slug: Option<&str>) -> i64 {
    let mut body = json!({ "target_url": target });
    if let Some(slug) = slug {
        body["slug"] = json!(slug);
    }
    let response = app.post_json_as("/api/v1/urls", body, cookie).await;
    assert_eq!(response.status, StatusCode::CREATED, "{}", response.body);
    response.json()["id"].as_i64().expect("link id")
}

#[tokio::test]
async fn batch_create_succeeds_for_session_and_bearer_token() {
    let app = TestApp::spawn().await;
    let (cookie, _) = app.register("alice@example.com", "supersecret").await;

    let response = app
        .post_json_as(
            "/api/v1/urls/batch",
            json!({
                "items": [
                    { "target_url": "https://example.com/one", "slug": "batch-one", "tags": ["launch"] },
                    { "target_url": "https://example.com/two", "title": "Two" },
                    { "target_url": "https://example.com/three" }
                ]
            }),
            &cookie,
        )
        .await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.body);
    let body = response.json();
    assert_eq!(body["created"], 3);
    assert_eq!(body["failed"], 0);
    let results = body["results"].as_array().expect("results array");
    assert_eq!(results.len(), 3);
    assert_eq!(results[0]["index"], 0);
    assert_eq!(results[0]["ok"], true);
    assert_eq!(results[0]["url"]["slug"], "batch-one");
    assert_eq!(results[0]["url"]["tags"], json!(["launch"]));
    assert_eq!(results[1]["url"]["title"], "Two");

    // Bearer API token works too.
    let token_res = app
        .post_json_as("/api/v1/tokens", json!({ "name": "ci" }), &cookie)
        .await;
    assert_eq!(token_res.status, StatusCode::CREATED, "{}", token_res.body);
    let token = token_res.json()["token"]
        .as_str()
        .expect("token")
        .to_string();

    let bearer_res = app
        .send(with_bearer(
            post_json(
                "/api/v1/urls/batch",
                json!({
                    "items": [
                        { "target_url": "https://example.com/four", "slug": "bearer-one" }
                    ]
                }),
            ),
            &token,
        ))
        .await;
    assert_eq!(bearer_res.status, StatusCode::OK, "{}", bearer_res.body);
    let bearer_body = bearer_res.json();
    assert_eq!(bearer_body["created"], 1);
    assert_eq!(bearer_body["failed"], 0);
    assert_eq!(bearer_body["results"][0]["url"]["slug"], "bearer-one");
}

#[tokio::test]
async fn batch_create_handles_partial_failures_and_quota() {
    let app = TestApp::spawn().await;
    let (admin_cookie, _) = app.register("admin@example.com", "supersecret").await;
    let (member_cookie, member_user) = app.register("member@example.com", "supersecret").await;
    let member_id = member_user["user"]["id"].as_i64().expect("member id");

    // Put member in a group with max_urls = 2.
    let group_res = app
        .post_json_as(
            "/api/v1/admin/groups",
            json!({ "name": "SmallQuota", "max_urls": 2 }),
            &admin_cookie,
        )
        .await;
    assert_eq!(group_res.status, StatusCode::CREATED, "{}", group_res.body);
    let group_id = group_res.json()["id"].as_i64().expect("group id");

    let assign_res = app
        .send(patch_json_as(
            &format!("/api/v1/admin/users/{member_id}"),
            json!({ "group_id": group_id }),
            &admin_cookie,
        ))
        .await;
    assert_eq!(assign_res.status, StatusCode::OK, "{}", assign_res.body);

    let response = app
        .post_json_as(
            "/api/v1/urls/batch",
            json!({
                "items": [
                    { "target_url": "https://example.com/1", "slug": "q-first" },
                    { "target_url": "javascript:alert(1)" },
                    { "target_url": "https://example.com/dup", "slug": "q-first" },
                    { "target_url": "https://example.com/2", "slug": "q-second" },
                    { "target_url": "https://example.com/3", "slug": "q-third" }
                ]
            }),
            &member_cookie,
        )
        .await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.body);
    let body = response.json();
    assert_eq!(body["created"], 2);
    assert_eq!(body["failed"], 3);
    let results = body["results"].as_array().expect("results");
    assert_eq!(results.len(), 5);

    assert_eq!(results[0]["ok"], true);
    assert_eq!(results[0]["url"]["slug"], "q-first");

    assert_eq!(results[1]["ok"], false);
    assert_eq!(results[1]["error"]["code"], "validation_error");

    assert_eq!(results[2]["ok"], false);
    assert_eq!(results[2]["error"]["code"], "conflict");

    assert_eq!(results[3]["ok"], true);
    assert_eq!(results[3]["url"]["slug"], "q-second");

    assert_eq!(results[4]["ok"], false);
    assert_eq!(results[4]["error"]["code"], "forbidden");
}

#[tokio::test]
async fn batch_create_rejects_empty_over_100_and_unauthenticated() {
    let app = TestApp::spawn().await;
    let (cookie, _) = app.register("alice@example.com", "supersecret").await;

    let unauth = app
        .post_json(
            "/api/v1/urls/batch",
            json!({ "items": [{ "target_url": "https://example.com" }] }),
        )
        .await;
    assert_eq!(unauth.status, StatusCode::UNAUTHORIZED);

    let empty = app
        .post_json_as("/api/v1/urls/batch", json!({ "items": [] }), &cookie)
        .await;
    assert_eq!(empty.status, StatusCode::BAD_REQUEST);
    assert_eq!(empty.json()["error"]["code"], "bad_request");

    let over: Vec<_> = (0..101)
        .map(|i| json!({ "target_url": format!("https://example.com/{i}") }))
        .collect();
    let too_many = app
        .post_json_as("/api/v1/urls/batch", json!({ "items": over }), &cookie)
        .await;
    assert_eq!(too_many.status, StatusCode::BAD_REQUEST);
    assert_eq!(too_many.json()["error"]["code"], "bad_request");
}

#[tokio::test]
async fn bulk_actions_enable_disable_tags_and_delete() {
    let app = TestApp::spawn().await;
    let (cookie, _) = app.register("alice@example.com", "supersecret").await;

    let id1 = create_link(&app, &cookie, "https://example.com/1", Some("b1")).await;
    let id2 = create_link(&app, &cookie, "https://example.com/2", Some("b2")).await;
    let id3 = create_link(&app, &cookie, "https://example.com/3", Some("b3")).await;

    // Disable id1 and id2 (with duplicate id1 to verify deduplication).
    let res = app
        .post_json_as(
            "/api/v1/urls/bulk",
            json!({ "action": "disable", "ids": [id1, id2, id1] }),
            &cookie,
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    assert_eq!(
        res.json(),
        json!({ "action": "disable", "affected": 2, "skipped": 0 })
    );

    assert_eq!(
        app.get_as(&format!("/api/v1/urls/{id1}"), &cookie)
            .await
            .json()["status"],
        "disabled"
    );
    assert_eq!(
        app.get_as(&format!("/api/v1/urls/{id3}"), &cookie)
            .await
            .json()["status"],
        "active"
    );

    // Enable all three.
    let res = app
        .post_json_as(
            "/api/v1/urls/bulk",
            json!({ "action": "enable", "ids": [id1, id2, id3] }),
            &cookie,
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    assert_eq!(
        res.json(),
        json!({ "action": "enable", "affected": 3, "skipped": 0 })
    );
    assert_eq!(
        app.get_as(&format!("/api/v1/urls/{id1}"), &cookie)
            .await
            .json()["status"],
        "active"
    );

    // Add tag to id1 and id2.
    let res = app
        .post_json_as(
            "/api/v1/urls/bulk",
            json!({ "action": "add_tag", "ids": [id1, id2], "tag": "promo" }),
            &cookie,
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    assert_eq!(
        res.json(),
        json!({ "action": "add_tag", "affected": 2, "skipped": 0 })
    );

    // Re-adding the same tag skips both.
    let res = app
        .post_json_as(
            "/api/v1/urls/bulk",
            json!({ "action": "add_tag", "ids": [id1, id2], "tag": "PROMO" }),
            &cookie,
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    assert_eq!(
        res.json(),
        json!({ "action": "add_tag", "affected": 0, "skipped": 2 })
    );

    // Remove tag across all 3: 2 affected, 1 skipped.
    let res = app
        .post_json_as(
            "/api/v1/urls/bulk",
            json!({ "action": "remove_tag", "ids": [id1, id2, id3], "tag": "promo" }),
            &cookie,
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    assert_eq!(
        res.json(),
        json!({ "action": "remove_tag", "affected": 2, "skipped": 1 })
    );
    assert_eq!(
        app.get_as(&format!("/api/v1/urls/{id1}"), &cookie)
            .await
            .json()["tags"],
        json!([])
    );

    // Soft-delete id1 and id2.
    let res = app
        .post_json_as(
            "/api/v1/urls/bulk",
            json!({ "action": "delete", "ids": [id1, id2] }),
            &cookie,
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    assert_eq!(
        res.json(),
        json!({ "action": "delete", "affected": 2, "skipped": 0 })
    );
    assert_eq!(
        app.get_as(&format!("/api/v1/urls/{id1}"), &cookie)
            .await
            .status,
        StatusCode::NOT_FOUND
    );

    // Deleting already-deleted links skips them.
    let res = app
        .post_json_as(
            "/api/v1/urls/bulk",
            json!({ "action": "delete", "ids": [id1, id2] }),
            &cookie,
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    assert_eq!(
        res.json(),
        json!({ "action": "delete", "affected": 0, "skipped": 2 })
    );
}

#[tokio::test]
async fn bulk_actions_enforce_ownership_allow_tags_and_validation() {
    let app = TestApp::spawn().await;
    let (admin_cookie, _) = app.register("admin@example.com", "supersecret").await;
    let (alice_cookie, _) = app.register("alice@example.com", "supersecret").await;
    let (bob_cookie, bob_user) = app.register("bob@example.com", "supersecret").await;
    let bob_id = bob_user["user"]["id"].as_i64().expect("bob id");

    let alice_link =
        create_link(&app, &alice_cookie, "https://example.com/a", Some("alice1")).await;
    let bob_link = create_link(&app, &bob_cookie, "https://example.com/b", Some("bob1")).await;

    // Cross-user isolation: Alice passes Bob's link ID alongside her own.
    let res = app
        .post_json_as(
            "/api/v1/urls/bulk",
            json!({ "action": "disable", "ids": [alice_link, bob_link, 999_999] }),
            &alice_cookie,
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    assert_eq!(
        res.json(),
        json!({ "action": "disable", "affected": 1, "skipped": 2 })
    );
    // Bob's link must remain active.
    assert_eq!(
        app.get_as(&format!("/api/v1/urls/{bob_link}"), &bob_cookie)
            .await
            .json()["status"],
        "active"
    );

    // Group toggle allow_tags = false rejects add_tag with 403.
    let group_res = app
        .post_json_as(
            "/api/v1/admin/groups",
            json!({ "name": "NoTags", "allow_tags": false }),
            &admin_cookie,
        )
        .await;
    assert_eq!(group_res.status, StatusCode::CREATED, "{}", group_res.body);
    let group_id = group_res.json()["id"].as_i64().expect("group id");

    let assign_res = app
        .send(patch_json_as(
            &format!("/api/v1/admin/users/{bob_id}"),
            json!({ "group_id": group_id }),
            &admin_cookie,
        ))
        .await;
    assert_eq!(assign_res.status, StatusCode::OK, "{}", assign_res.body);

    let denied = app
        .post_json_as(
            "/api/v1/urls/bulk",
            json!({ "action": "add_tag", "ids": [bob_link], "tag": "nope" }),
            &bob_cookie,
        )
        .await;
    assert_eq!(denied.status, StatusCode::FORBIDDEN, "{}", denied.body);

    // Validation errors: empty ids, >100 ids, invalid action, missing tag, unauth.
    let unauth = app
        .post_json(
            "/api/v1/urls/bulk",
            json!({ "action": "disable", "ids": [alice_link] }),
        )
        .await;
    assert_eq!(unauth.status, StatusCode::UNAUTHORIZED);

    let empty = app
        .post_json_as(
            "/api/v1/urls/bulk",
            json!({ "action": "disable", "ids": [] }),
            &alice_cookie,
        )
        .await;
    assert_eq!(empty.status, StatusCode::BAD_REQUEST);

    let over: Vec<i64> = (1..=101).collect();
    let too_many = app
        .post_json_as(
            "/api/v1/urls/bulk",
            json!({ "action": "disable", "ids": over }),
            &alice_cookie,
        )
        .await;
    assert_eq!(too_many.status, StatusCode::BAD_REQUEST);

    let bad_action = app
        .post_json_as(
            "/api/v1/urls/bulk",
            json!({ "action": "explode", "ids": [alice_link] }),
            &alice_cookie,
        )
        .await;
    assert_eq!(bad_action.status, StatusCode::BAD_REQUEST);

    let missing_tag = app
        .post_json_as(
            "/api/v1/urls/bulk",
            json!({ "action": "add_tag", "ids": [alice_link] }),
            &alice_cookie,
        )
        .await;
    assert_eq!(missing_tag.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn dashboard_bulk_form_works_and_renders_across_all_six_themes() {
    let app = TestApp::spawn().await;
    let (cookie, _) = app.register("alice@example.com", "supersecret").await;

    let id1 = create_link(&app, &cookie, "https://example.com/f1", Some("form1")).await;
    let id2 = create_link(&app, &cookie, "https://example.com/f2", Some("form2")).await;

    // Every built-in theme renders the dashboard with the bulk toolbar and checkboxes.
    for theme in ["verdant", "aurora", "paper", "signal", "gilded", "swiss"] {
        let mut req = get_as("/app", &cookie);
        req.headers_mut().insert(
            header::COOKIE,
            format!("{cookie}; urlet_theme={theme}")
                .parse()
                .expect("cookie header"),
        );
        let page = app.send(req).await;
        assert_eq!(page.status, StatusCode::OK, "theme {theme} failed");
        assert!(
            page.body.contains("action=\"/app/urls/bulk\""),
            "theme {theme} missing bulk form action"
        );
        assert!(
            page.body.contains("data-bulk-all"),
            "theme {theme} missing select-all checkbox"
        );
        assert!(
            page.body.contains(&format!("value=\"{id1}\"")),
            "theme {theme} missing row checkbox"
        );
    }

    // Repeated `ids` form fields work for disable, add_tag, and delete.
    let disable_res = app
        .send(post_form_as(
            "/app/urls/bulk",
            &format!("ids={id1}&ids={id2}&action=disable"),
            &cookie,
        ))
        .await;
    assert_eq!(disable_res.status, StatusCode::SEE_OTHER);
    assert_eq!(
        disable_res.header("location").as_deref(),
        Some("/app?ok=bulk_disabled")
    );
    assert_eq!(
        app.get_as(&format!("/api/v1/urls/{id1}"), &cookie)
            .await
            .json()["status"],
        "disabled"
    );
    assert_eq!(
        app.get_as(&format!("/api/v1/urls/{id2}"), &cookie)
            .await
            .json()["status"],
        "disabled"
    );

    let tag_res = app
        .send(post_form_as(
            "/app/urls/bulk",
            &format!("ids={id1}&ids={id2}&action=add_tag&tag=launch"),
            &cookie,
        ))
        .await;
    assert_eq!(tag_res.status, StatusCode::SEE_OTHER);
    assert_eq!(
        tag_res.header("location").as_deref(),
        Some("/app?ok=bulk_tagged")
    );
    assert_eq!(
        app.get_as(&format!("/api/v1/urls/{id1}"), &cookie)
            .await
            .json()["tags"],
        json!(["launch"])
    );

    let delete_res = app
        .send(post_form_as(
            "/app/urls/bulk",
            &format!("ids={id1}&action=delete"),
            &cookie,
        ))
        .await;
    assert_eq!(delete_res.status, StatusCode::SEE_OTHER);
    assert_eq!(
        delete_res.header("location").as_deref(),
        Some("/app?ok=bulk_deleted")
    );
    assert_eq!(
        app.get_as(&format!("/api/v1/urls/{id1}"), &cookie)
            .await
            .status,
        StatusCode::NOT_FOUND
    );

    let empty_res = app
        .send(post_form_as("/app/urls/bulk", "action=disable", &cookie))
        .await;
    assert_eq!(empty_res.status, StatusCode::SEE_OTHER);
    assert_eq!(
        empty_res.header("location").as_deref(),
        Some("/app?err=bulk_empty")
    );
}

#[tokio::test]
async fn bulk_enable_skips_admin_locked_links() {
    let app = TestApp::spawn().await;
    let (admin_cookie, _) = app.register("admin@example.com", "supersecret").await;
    let (alice_cookie, _) = app.register("alice@example.com", "supersecret").await;

    let owner_disabled =
        create_link(&app, &alice_cookie, "https://example.com/1", Some("od")).await;
    let admin_locked = create_link(&app, &alice_cookie, "https://example.com/2", Some("al")).await;

    // Owner disables the first link; administrator disables (locks) the second.
    let res = app
        .send(patch_json_as(
            &format!("/api/v1/urls/{owner_disabled}"),
            json!({ "status": "disabled" }),
            &alice_cookie,
        ))
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);

    let res = app
        .send(patch_json_as(
            &format!("/api/v1/admin/urls/{admin_locked}"),
            json!({ "status": "disabled" }),
            &admin_cookie,
        ))
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);

    // Bulk enable re-enables the owner-disabled link and skips the admin-locked one.
    let res = app
        .post_json_as(
            "/api/v1/urls/bulk",
            json!({ "action": "enable", "ids": [owner_disabled, admin_locked] }),
            &alice_cookie,
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    assert_eq!(
        res.json(),
        json!({ "action": "enable", "affected": 1, "skipped": 1 })
    );

    let first = app
        .get_as(&format!("/api/v1/urls/{owner_disabled}"), &alice_cookie)
        .await
        .json();
    assert_eq!(first["status"], "active");

    let second = app
        .get_as(&format!("/api/v1/urls/{admin_locked}"), &alice_cookie)
        .await
        .json();
    assert_eq!(second["status"], "disabled");
    assert_eq!(second["admin_locked"], true);
}

#[tokio::test]
async fn batch_create_enforces_captcha_for_cookies_and_exempts_bearer_tokens() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    // Minimal local HTTP server mocking a Turnstile siteverify endpoint.
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind mock");
    let addr = listener.local_addr().expect("mock addr");
    let server = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf).await;
            let body = r#"{"success":true,"hostname":"localhost"}"#;
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(reply.as_bytes()).await;
        }
    });

    let verify_url = format!("http://{addr}/siteverify");
    let app = TestApp::spawn_with(|config| {
        config.captcha_verify_url = Some(verify_url);
    })
    .await;
    let (admin_cookie, _) = app.register("admin@example.com", "supersecret").await;

    // Enable captcha_on_create with Turnstile keys.
    let settings_res = app
        .send(common::put_json_as(
            "/api/v1/admin/settings",
            json!({
                "captcha_provider": "turnstile",
                "captcha_site_key": "test-site-key",
                "captcha_secret_key": "test-secret-key",
                "captcha_on_create": "true"
            }),
            &admin_cookie,
        ))
        .await;
    assert_eq!(settings_res.status, StatusCode::OK, "{}", settings_res.body);

    // Session cookie without captcha_token is rejected with 400 captcha_failed.
    let missing = app
        .post_json_as(
            "/api/v1/urls/batch",
            json!({ "items": [{ "target_url": "https://example.com/c1" }] }),
            &admin_cookie,
        )
        .await;
    assert_eq!(missing.status, StatusCode::BAD_REQUEST, "{}", missing.body);
    assert_eq!(missing.json()["error"]["code"], "captcha_failed");

    // Session cookie with a valid captcha_token succeeds.
    let valid = app
        .post_json_as(
            "/api/v1/urls/batch",
            json!({
                "items": [{ "target_url": "https://example.com/c2", "slug": "cap-ok" }],
                "captcha_token": "good-token"
            }),
            &admin_cookie,
        )
        .await;
    assert_eq!(valid.status, StatusCode::OK, "{}", valid.body);
    assert_eq!(valid.json()["created"], 1);

    // Bearer API token is exempt and needs no captcha_token.
    let token_res = app
        .post_json_as(
            "/api/v1/tokens",
            json!({ "name": "batch-ci" }),
            &admin_cookie,
        )
        .await;
    assert_eq!(token_res.status, StatusCode::CREATED, "{}", token_res.body);
    let token = token_res.json()["token"]
        .as_str()
        .expect("token")
        .to_string();

    let bearer = app
        .send(with_bearer(
            post_json(
                "/api/v1/urls/batch",
                json!({
                    "items": [{ "target_url": "https://example.com/c3", "slug": "cap-bearer" }]
                }),
            ),
            &token,
        ))
        .await;
    assert_eq!(bearer.status, StatusCode::OK, "{}", bearer.body);
    assert_eq!(bearer.json()["created"], 1);

    server.abort();
}

#[tokio::test]
async fn batch_create_charges_rate_limit_per_item() {
    let app = TestApp::spawn().await;
    let (cookie, user) = app.register("alice@example.com", "supersecret").await;
    let user_key = user["user"]["id"].as_i64().expect("user id").to_string();

    // Drain 118 of the 120 hourly create_url tokens, leaving room for exactly 2 items.
    for _ in 0..118 {
        app.state
            .limiters
            .create_url
            .check(&user_key)
            .expect("within initial budget");
    }

    let res = app
        .post_json_as(
            "/api/v1/urls/batch",
            json!({
                "items": [
                    { "target_url": "https://example.com/r1", "slug": "rl-1" },
                    { "target_url": "https://example.com/r2", "slug": "rl-2" },
                    { "target_url": "https://example.com/r3", "slug": "rl-3" },
                    { "target_url": "https://example.com/r4", "slug": "rl-4" }
                ]
            }),
            &cookie,
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    let body = res.json();
    assert_eq!(body["created"], 2);
    assert_eq!(body["failed"], 2);
    let results = body["results"].as_array().expect("results");
    assert_eq!(results[0]["ok"], true);
    assert_eq!(results[1]["ok"], true);
    assert_eq!(results[2]["ok"], false);
    assert_eq!(results[2]["error"]["code"], "rate_limited");
    assert_eq!(results[3]["ok"], false);
    assert_eq!(results[3]["error"]["code"], "rate_limited");
}
