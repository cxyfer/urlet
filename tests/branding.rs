//! Integration tests for configurable site branding (site name, landing tagline
//! and custom footer links) across the API, admin form and all six themes.

mod common;

use axum::http::StatusCode;
use common::{post_form_as, put_json_as, TestApp};
use serde_json::json;
use urlet::services::settings::Settings;
use urlet::services::theme;

const OLD_SETTINGS_FORM: &str = "site_name=Acme+Links&registration_mode=open&default_slug_length=7&max_urls_per_user=1000&default_redirect_type=302&click_retention_days=0";

#[tokio::test]
async fn defaults_render_urlet_and_localized_tagline() {
    let app = TestApp::spawn().await;
    let (admin, _) = app.register("admin@example.com", "supersecret").await;

    let snapshot = app.get_as("/api/v1/admin/settings", &admin).await.json();
    assert_eq!(snapshot["site_name"], "urlet");
    assert_eq!(snapshot["site_tagline"], "");
    assert_eq!(snapshot["footer_links"], "");

    let landing = app.get("/").await;
    assert_eq!(landing.status, StatusCode::OK);
    assert!(landing.body.contains("<title>urlet"));
    assert!(landing
        .body
        .contains("Short links for teams that like to keep things simple."));
    assert!(!landing.body.contains("footer-custom"));
}

#[tokio::test]
async fn api_updates_are_admin_only_atomic_and_survive_reload() {
    let app = TestApp::spawn().await;
    let (admin, _) = app.register("admin@example.com", "supersecret").await;
    let (member, _) = app.register("member@example.com", "supersecret").await;

    // Non-admin gets 403; unauthenticated gets 401.
    let forbidden = app
        .send(put_json_as(
            "/api/v1/admin/settings",
            json!({ "site_name": "Hijacked" }),
            &member,
        ))
        .await;
    assert_eq!(forbidden.status, StatusCode::FORBIDDEN);

    let unauth = app
        .send(put_json_as(
            "/api/v1/admin/settings",
            json!({ "site_name": "Hijacked" }),
            "",
        ))
        .await;
    assert_eq!(unauth.status, StatusCode::UNAUTHORIZED);

    // Valid update via API.
    let saved = app
        .send(put_json_as(
            "/api/v1/admin/settings",
            json!({
                "site_name": "Acme Go",
                "site_tagline": "Internal short links for Acme Corp",
                "footer_links": "Privacy | https://acme.example/privacy\nStatus | http://status.acme.example"
            }),
            &admin,
        ))
        .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.body);
    let body = saved.json();
    assert_eq!(body["site_name"], "Acme Go");
    assert_eq!(body["site_tagline"], "Internal short links for Acme Corp");
    assert_eq!(
        body["footer_links"],
        "Privacy | https://acme.example/privacy\nStatus | http://status.acme.example"
    );

    // Atomic rejection on invalid footer_links leaves site_name and cache untouched.
    for bad in [
        "XSS | javascript:alert(1)",
        "Data | data:text/html,hello",
        "NoSeparator https://acme.example",
    ] {
        let rejected = app
            .send(put_json_as(
                "/api/v1/admin/settings",
                json!({
                    "site_name": "Must Not Save",
                    "footer_links": bad
                }),
                &admin,
            ))
            .await;
        assert_eq!(
            rejected.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{bad}: {}",
            rejected.body
        );
        assert_eq!(app.state.settings.site_name(), "Acme Go");
        assert_eq!(
            app.state.settings.footer_links_raw(),
            "Privacy | https://acme.example/privacy\nStatus | http://status.acme.example"
        );
    }

    // Persists across a fresh Settings::load from the database.
    let reloaded = Settings::load(&app.state.db, &app.state.config)
        .await
        .expect("reload settings");
    let branding = reloaded.branding();
    assert_eq!(branding.site_name, "Acme Go");
    assert_eq!(
        branding.site_tagline.as_deref(),
        Some("Internal short links for Acme Corp")
    );
    assert_eq!(branding.footer_links.len(), 2);
    assert_eq!(branding.footer_links[0].label, "Privacy");
    assert_eq!(branding.footer_links[0].url, "https://acme.example/privacy");
}

#[tokio::test]
async fn admin_html_form_updates_preserves_old_forms_and_reverts_on_clear() {
    let app = TestApp::spawn().await;
    let (admin, _) = app.register("admin@example.com", "supersecret").await;

    let form_body = format!(
        "{OLD_SETTINGS_FORM}&site_tagline=Fast+team+links&footer_links=Docs+%7C+https%3A%2F%2Fdocs.acme.example"
    );
    let saved = app
        .send(post_form_as("/app/admin/settings", &form_body, &admin))
        .await;
    assert_eq!(saved.status, StatusCode::SEE_OTHER, "{}", saved.body);
    assert_eq!(
        saved.header("location").as_deref(),
        Some("/app/admin/settings?ok=saved")
    );
    assert_eq!(app.state.settings.site_name(), "Acme Links");
    assert_eq!(
        app.state.settings.site_tagline().as_deref(),
        Some("Fast team links")
    );
    assert_eq!(
        app.state.settings.footer_links_raw(),
        "Docs | https://docs.acme.example"
    );

    // An older form omitting site_tagline and footer_links preserves existing values.
    let old_submit = app
        .send(post_form_as(
            "/app/admin/settings",
            OLD_SETTINGS_FORM,
            &admin,
        ))
        .await;
    assert_eq!(old_submit.status, StatusCode::SEE_OTHER);
    assert_eq!(
        old_submit.header("location").as_deref(),
        Some("/app/admin/settings?ok=saved")
    );
    assert_eq!(
        app.state.settings.site_tagline().as_deref(),
        Some("Fast team links")
    );
    assert_eq!(
        app.state.settings.footer_links_raw(),
        "Docs | https://docs.acme.example"
    );

    // Invalid footer_links on HTML form returns 422, preserves user input and leaves DB untouched.
    let invalid_form = format!(
        "{OLD_SETTINGS_FORM}&site_tagline=New+Tagline&footer_links=Bad+%7C+javascript%3Aalert(1)"
    );
    let rejected = app
        .send(post_form_as("/app/admin/settings", &invalid_form, &admin))
        .await;
    assert_eq!(rejected.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(rejected.body.contains("footer-links-error"));
    assert!(rejected.body.contains("javascript:alert(1)"));
    assert_eq!(
        app.state.settings.site_tagline().as_deref(),
        Some("Fast team links")
    );
    assert_eq!(
        app.state.settings.footer_links_raw(),
        "Docs | https://docs.acme.example"
    );

    // Clearing all three fields reverts to defaults.
    let cleared_form = "site_name=&site_tagline=&footer_links=&registration_mode=open&default_slug_length=7&max_urls_per_user=1000&default_redirect_type=302&click_retention_days=0";
    let cleared = app
        .send(post_form_as("/app/admin/settings", cleared_form, &admin))
        .await;
    assert_eq!(cleared.status, StatusCode::SEE_OTHER, "{}", cleared.body);
    assert_eq!(
        cleared.header("location").as_deref(),
        Some("/app/admin/settings?ok=saved")
    );
    assert_eq!(app.state.settings.site_name(), "urlet");
    assert_eq!(app.state.settings.site_tagline(), None);
    assert_eq!(app.state.settings.footer_links_raw(), "");

    let landing = app.get("/").await;
    assert!(landing.body.contains("<title>urlet"));
    assert!(landing
        .body
        .contains("Short links for teams that like to keep things simple."));
    assert!(!landing.body.contains("footer-custom"));
}

#[tokio::test]
async fn custom_branding_renders_across_all_six_themes_and_escapes_html() {
    let app = TestApp::spawn().await;
    let (admin, _) = app.register("admin@example.com", "supersecret").await;

    let saved = app
        .send(put_json_as(
            "/api/v1/admin/settings",
            json!({
                "site_name": "Brand <script>alert(1)</script> & Co",
                "site_tagline": "Tagline <b>bold</b> & \"quoted\"",
                "footer_links": "Terms & <Policy> | https://example.com/terms?a=1&b=2\nHelp | https://example.com/help"
            }),
            &admin,
        ))
        .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.body);

    let escaped_name = "Brand &lt;script&gt;alert(1)&lt;/script&gt; &amp; Co";
    let escaped_tagline = "Tagline &lt;b&gt;bold&lt;/b&gt; &amp; &quot;quoted&quot;";
    let escaped_label = "Terms &amp; &lt;Policy&gt;";
    let escaped_url = "https://example.com/terms?a=1&amp;b=2";

    for theme in theme::ALL {
        let cookie = format!("{admin}; urlet_theme={}", theme.key());

        // Landing page
        let landing = app.get_as("/", &cookie).await;
        assert_eq!(landing.status, StatusCode::OK, "{}", theme.key());
        assert!(
            landing.body.contains(escaped_name),
            "landing missing escaped site_name in theme {}",
            theme.key()
        );
        assert!(
            !landing.body.contains("<script>alert(1)</script>"),
            "raw script tag must never appear in theme {}",
            theme.key()
        );
        assert!(
            landing.body.contains(escaped_tagline),
            "landing missing escaped site_tagline in theme {}",
            theme.key()
        );
        assert!(
            landing.body.contains(escaped_label),
            "landing missing escaped footer link label in theme {}",
            theme.key()
        );
        assert!(
            landing.body.contains(escaped_url),
            "landing missing escaped footer link url in theme {}",
            theme.key()
        );
        assert!(
            landing
                .body
                .contains("target=\"_blank\" rel=\"noopener noreferrer\""),
            "landing missing safe link rel attributes in theme {}",
            theme.key()
        );

        // Authenticated dashboard page (exercises base.html + app_base.html)
        let dashboard = app.get_as("/app", &cookie).await;
        assert_eq!(dashboard.status, StatusCode::OK, "{}", theme.key());
        assert!(
            dashboard.body.contains(escaped_name),
            "dashboard missing site_name in theme {}",
            theme.key()
        );
        assert!(
            dashboard.body.contains("https://example.com/help"),
            "dashboard missing footer link in theme {}",
            theme.key()
        );
    }

    // HTML error page also uses configured site_name and footer_links.
    let not_found = app.get("/nonexistent-slug-for-branding-test").await;
    assert_eq!(not_found.status, StatusCode::NOT_FOUND);
    assert!(not_found.body.contains(escaped_name));
    assert!(not_found.body.contains("https://example.com/help"));
}
