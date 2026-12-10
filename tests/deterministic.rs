//! Deterministic runtime tests driven by injectable `ManualClock` and `SeededRng`
//! (docs/RELIABILITY.md, Layer 5).
//!
//! No `tokio::time::sleep` is required: rate-limit refills, uptime readings and
//! slug allocation advance deterministically under test control.

mod common;

use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use common::TestApp;
use serde_json::json;
use time::macros::datetime;
use urlet::model::{ManualClock, SeededRng, ValidSlug};

#[tokio::test]
async fn login_rate_limit_refills_deterministically_without_sleeping() {
    let clock = Arc::new(ManualClock::new(datetime!(2026-06-01 12:00:00 UTC)));
    let rng = Arc::new(SeededRng::from_seed_u64(42));
    let app = TestApp::spawn_with_runtime(|_| {}, clock.clone(), rng).await;
    app.register("rate@example.com", "correct-password").await;

    // Drain the 10-attempt per-account login bucket.
    for _ in 0..10 {
        let resp = app
            .post_json(
                "/api/v1/auth/login",
                json!({ "email": "rate@example.com", "password": "wrong-password" }),
            )
            .await;
        assert_eq!(resp.status, StatusCode::UNAUTHORIZED);
    }

    // 11th attempt immediately hits 429 Too Many Requests.
    let blocked = app
        .post_json(
            "/api/v1/auth/login",
            json!({ "email": "rate@example.com", "password": "correct-password" }),
        )
        .await;
    assert_eq!(blocked.status, StatusCode::TOO_MANY_REQUESTS);

    // Advance the injected clock by 60 seconds (enough to refill > 1 token at 10/300s)
    // without sleeping a single real millisecond.
    clock.advance(Duration::from_secs(60));

    let allowed = app
        .post_json(
            "/api/v1/auth/login",
            json!({ "email": "rate@example.com", "password": "correct-password" }),
        )
        .await;
    assert_eq!(allowed.status, StatusCode::OK);
}

#[tokio::test]
async fn uptime_seconds_tracks_manual_clock() {
    let clock = Arc::new(ManualClock::new(datetime!(2026-06-01 00:00:00 UTC)));
    let rng = Arc::new(SeededRng::from_seed_u64(7));
    let app = TestApp::spawn_with_runtime(|_| {}, clock.clone(), rng).await;

    assert_eq!(app.state.uptime_seconds(), 0);
    clock.advance(Duration::from_secs(3_661));
    assert_eq!(app.state.uptime_seconds(), 3_661);
}

#[test]
fn seeded_rng_reproduces_identical_slug_sequences() {
    let first = SeededRng::from_seed_u64(0xDEAD_BEEF);
    let second = SeededRng::from_seed_u64(0xDEAD_BEEF);

    let seq_a: Vec<String> = (0..16)
        .map(|_| ValidSlug::generate_with(8, &first).into_string())
        .collect();
    let seq_b: Vec<String> = (0..16)
        .map(|_| ValidSlug::generate_with(8, &second).into_string())
        .collect();

    assert_eq!(seq_a, seq_b);
}

#[tokio::test]
async fn seeded_rng_reproduces_identical_auto_slugs_over_http() {
    let run = || async {
        let clock = Arc::new(ManualClock::new(datetime!(2026-06-01 00:00:00 UTC)));
        let rng = Arc::new(SeededRng::from_seed_u64(0xC0DE_1234));
        let app = TestApp::spawn_with_runtime(|_| {}, clock, rng).await;
        let (cookie, _) = app.register("rng-http@example.com", "strongpassword").await;

        let mut slugs = Vec::new();
        for i in 0..3 {
            let resp = app
                .post_json_as(
                    "/api/v1/urls",
                    json!({ "target_url": format!("https://example.com/rng/{i}") }),
                    &cookie,
                )
                .await;
            assert_eq!(resp.status, StatusCode::CREATED);
            slugs.push(resp.json()["slug"].as_str().expect("slug").to_string());
        }
        slugs
    };

    let first_run = run().await;
    let second_run = run().await;
    assert_eq!(first_run, second_run);
}
