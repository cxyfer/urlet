//! Stateful model-based & cross-backend differential testing (docs/RELIABILITY.md, Layer 3).
//!
//! Drives a pure in-memory reference model (`RefModel`) alongside a real
//! `TestApp` through deterministic seeded sequences of link lifecycle
//! operations. Runs automatically against both SQLite (`Lints and tests` CI)
//! and PostgreSQL (`PostgreSQL` CI), verifying `SQLite == RefModel == PostgreSQL`.

mod common;

use std::collections::BTreeMap;

use axum::http::StatusCode;
use common::{delete_as, get, get_as, patch_json_as, post_json, TestApp};
use serde_json::json;

#[derive(Debug, Clone)]
struct ModelLink {
    id: i64,
    slug: String,
    target_url: String,
    active: bool,
    admin_locked: bool,
    password: Option<String>,
    max_clicks: Option<i64>,
    clicks: i64,
    deleted: bool,
}

impl ModelLink {
    fn live(&self) -> bool {
        !self.deleted
    }

    fn limit_reached(&self) -> bool {
        self.max_clicks.is_some_and(|cap| self.clicks >= cap)
    }
}

/// Deterministic xorshift64 PRNG so failure traces are 100% reproducible by seed.
struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn usize(&mut self, upper: usize) -> usize {
        (self.next_u64() as usize) % upper
    }
}

#[derive(Default)]
struct RefModel {
    quota: usize,
    next_slug: usize,
    links: BTreeMap<usize, ModelLink>,
}

impl RefModel {
    fn new(quota: usize) -> Self {
        Self {
            quota,
            next_slug: 0,
            links: BTreeMap::new(),
        }
    }

    fn live_count(&self) -> usize {
        self.links.values().filter(|link| link.live()).count()
    }
}

/// Wait until the async click recorder has committed `expected` clicks so
/// `max_clicks` state transitions stay deterministic under both SQLite & Postgres.
async fn wait_for_click_count(app: &TestApp, url_id: i64, expected: i64) {
    for _ in 0..100 {
        let count: i64 = sqlx::query_scalar("SELECT click_count FROM urls WHERE id = $1")
            .bind(url_id)
            .fetch_one(&app.state.db)
            .await
            .expect("query click_count");
        if count >= expected {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(15)).await;
    }
    panic!("timed out waiting for url {url_id} click_count to reach {expected}");
}

async fn run_model_sequence(seed: u64, steps: usize) -> usize {
    let app = TestApp::spawn().await;
    let (admin_cookie, _) = app
        .register("model-admin@example.com", "adminpass123")
        .await;

    // Create a group with a small quota (4 links) so quota boundaries are hit frequently.
    let group_resp = app
        .post_json_as(
            "/api/v1/admin/groups",
            json!({
                "name": format!("model-group-{seed}"),
                "max_urls": 4,
                "allow_custom_slug": true,
                "allow_password": true,
                "allow_max_clicks": true
            }),
            &admin_cookie,
        )
        .await;
    assert_eq!(group_resp.status, StatusCode::CREATED);
    let group_id = group_resp.json()["id"].as_i64().expect("group id");

    let (owner_cookie, owner_user) = app
        .register("model-owner@example.com", "ownerpass123")
        .await;
    let owner_id = owner_user["user"]["id"].as_i64().expect("owner id");
    let assign = app
        .send(patch_json_as(
            &format!("/api/v1/admin/users/{owner_id}"),
            json!({ "group_id": group_id }),
            &admin_cookie,
        ))
        .await;
    assert_eq!(assign.status, StatusCode::OK);

    let mut rng = Rng(seed);
    let mut model = RefModel::new(4);
    let mut successful_unlocks = 0usize;

    for step in 0..steps {
        let op = if model.links.is_empty() {
            0
        } else {
            rng.usize(9)
        };

        match op {
            // 0, 1: Create link (with optional password or click cap).
            0 | 1 => {
                let idx = model.next_slug;
                model.next_slug += 1;
                let slug = format!("m-{seed}-{idx}");
                let target_url = format!("https://example.com/s{seed}/item-{idx}");
                let password = (rng.usize(3) == 0).then(|| format!("pw-{idx}"));
                let max_clicks = (rng.usize(3) == 0).then(|| (rng.usize(2) + 1) as i64);

                let mut payload = json!({
                    "slug": slug,
                    "target_url": target_url,
                });
                if let Some(pw) = &password {
                    payload["password"] = json!(pw);
                }
                if let Some(cap) = max_clicks {
                    payload["max_clicks"] = json!(cap);
                }

                let resp = app
                    .post_json_as("/api/v1/urls", payload, &owner_cookie)
                    .await;
                if model.live_count() < model.quota {
                    assert_eq!(
                        resp.status,
                        StatusCode::CREATED,
                        "seed={seed} step={step}: create under quota should succeed, body={}",
                        resp.body
                    );
                    let id = resp.json()["id"].as_i64().expect("created id");
                    model.links.insert(
                        idx,
                        ModelLink {
                            id,
                            slug,
                            target_url,
                            active: true,
                            admin_locked: false,
                            password,
                            max_clicks,
                            clicks: 0,
                            deleted: false,
                        },
                    );
                } else {
                    assert_eq!(
                        resp.status,
                        StatusCode::FORBIDDEN,
                        "seed={seed} step={step}: create at quota should return 403"
                    );
                }
            }

            // 2: Update target URL.
            2 => {
                let key = *model
                    .links
                    .keys()
                    .nth(rng.usize(model.links.len()))
                    .expect("key");
                let link = model.links.get_mut(&key).expect("link");
                let next_target = format!("https://example.com/s{seed}/updated-{step}");
                let resp = app
                    .send(patch_json_as(
                        &format!("/api/v1/urls/{}", link.id),
                        json!({ "target_url": next_target }),
                        &owner_cookie,
                    ))
                    .await;
                if link.deleted {
                    assert_eq!(
                        resp.status,
                        StatusCode::NOT_FOUND,
                        "seed={seed} step={step}"
                    );
                } else {
                    assert_eq!(resp.status, StatusCode::OK, "seed={seed} step={step}");
                    link.target_url = next_target;
                }
            }

            // 3: Owner disable.
            3 => {
                let key = *model
                    .links
                    .keys()
                    .nth(rng.usize(model.links.len()))
                    .expect("key");
                let link = model.links.get_mut(&key).expect("link");
                let resp = app
                    .send(patch_json_as(
                        &format!("/api/v1/urls/{}", link.id),
                        json!({ "status": "disabled" }),
                        &owner_cookie,
                    ))
                    .await;
                if link.deleted {
                    assert_eq!(
                        resp.status,
                        StatusCode::NOT_FOUND,
                        "seed={seed} step={step}"
                    );
                } else {
                    assert_eq!(resp.status, StatusCode::OK, "seed={seed} step={step}");
                    link.active = false;
                }
            }

            // 4: Owner enable (must be refused with 403 whenever admin_locked!).
            4 => {
                let key = *model
                    .links
                    .keys()
                    .nth(rng.usize(model.links.len()))
                    .expect("key");
                let link = model.links.get_mut(&key).expect("link");
                let resp = app
                    .send(patch_json_as(
                        &format!("/api/v1/urls/{}", link.id),
                        json!({ "status": "active" }),
                        &owner_cookie,
                    ))
                    .await;
                if link.deleted {
                    assert_eq!(
                        resp.status,
                        StatusCode::NOT_FOUND,
                        "seed={seed} step={step}"
                    );
                } else if link.admin_locked {
                    assert_eq!(
                        resp.status,
                        StatusCode::FORBIDDEN,
                        "seed={seed} step={step}: AdminLockDominatesOwner violated"
                    );
                } else {
                    assert_eq!(resp.status, StatusCode::OK, "seed={seed} step={step}");
                    link.active = true;
                }
            }

            // 5: Admin disable (sets admin_locked) or enable (clears admin_locked).
            5 => {
                let key = *model
                    .links
                    .keys()
                    .nth(rng.usize(model.links.len()))
                    .expect("key");
                let link = model.links.get_mut(&key).expect("link");
                let disable = rng.usize(2) == 0;
                let status_str = if disable { "disabled" } else { "active" };
                let resp = app
                    .send(patch_json_as(
                        &format!("/api/v1/admin/urls/{}", link.id),
                        json!({ "status": status_str }),
                        &admin_cookie,
                    ))
                    .await;
                if link.deleted {
                    assert_eq!(
                        resp.status,
                        StatusCode::NOT_FOUND,
                        "seed={seed} step={step}"
                    );
                } else {
                    assert_eq!(resp.status, StatusCode::OK, "seed={seed} step={step}");
                    link.active = !disable;
                    link.admin_locked = disable;
                }
            }

            // 6: Public redirect check (verifies state machine & zero target leakage!).
            6 => {
                let key = *model
                    .links
                    .keys()
                    .nth(rng.usize(model.links.len()))
                    .expect("key");
                let link = model.links.get_mut(&key).expect("link");
                let resp = app.send(get(&format!("/{}", link.slug))).await;

                if link.deleted || !link.active {
                    assert_eq!(
                        resp.status,
                        StatusCode::NOT_FOUND,
                        "seed={seed} step={step}"
                    );
                    assert!(resp.header("location").is_none());
                    assert!(!resp.body.contains(&link.target_url));
                } else if link.limit_reached() {
                    assert_eq!(resp.status, StatusCode::GONE, "seed={seed} step={step}");
                    assert!(resp.header("location").is_none());
                    assert!(!resp.body.contains(&link.target_url));
                } else if link.password.is_some() {
                    // Password prompt must return 200 and NEVER leak target_url.
                    assert_eq!(resp.status, StatusCode::OK, "seed={seed} step={step}");
                    assert!(resp.header("location").is_none());
                    assert!(
                        !resp.body.contains(&link.target_url),
                        "seed={seed} step={step}: NoTargetLeakWhileLocked violated!"
                    );
                } else {
                    assert_eq!(resp.status, StatusCode::FOUND, "seed={seed} step={step}");
                    assert_eq!(
                        resp.header("location").as_deref(),
                        Some(link.target_url.as_str())
                    );
                    link.clicks += 1;
                    wait_for_click_count(&app, link.id, link.clicks).await;
                }
            }

            // 7: Unlock password-protected link (wrong vs right password).
            7 => {
                let key = *model
                    .links
                    .keys()
                    .nth(rng.usize(model.links.len()))
                    .expect("key");
                let link = model.links.get_mut(&key).expect("link");
                if let Some(pw) = link.password.clone() {
                    let try_right = rng.usize(2) == 0;
                    let attempt = if try_right { pw.as_str() } else { "wrong-pw" };
                    let resp = app
                        .send(post_json(
                            &format!("/{}/unlock", link.slug),
                            json!({ "password": attempt }),
                        ))
                        .await;
                    if link.deleted || !link.active {
                        assert_eq!(
                            resp.status,
                            StatusCode::NOT_FOUND,
                            "seed={seed} step={step}"
                        );
                    } else if link.limit_reached() {
                        assert_eq!(resp.status, StatusCode::GONE, "seed={seed} step={step}");
                    } else if try_right {
                        assert_eq!(resp.status, StatusCode::OK, "seed={seed} step={step}");
                        let expected_local = format!("/{}", link.slug);
                        assert_eq!(
                            resp.json()["redirect"].as_str(),
                            Some(expected_local.as_str()),
                            "seed={seed} step={step}: unlock returns local slug path"
                        );
                        // Follow the issued unlock cookie to verify the actual redirect & click count.
                        let unlock_cookie = resp
                            .header("set-cookie")
                            .expect("unlock cookie")
                            .split(';')
                            .next()
                            .expect("cookie pair")
                            .to_string();
                        let follow = app.send(get_as(&expected_local, &unlock_cookie)).await;
                        assert_eq!(follow.status, StatusCode::FOUND, "seed={seed} step={step}");
                        assert_eq!(
                            follow.header("location").as_deref(),
                            Some(link.target_url.as_str()),
                            "seed={seed} step={step}: unlocked GET must redirect to target_url"
                        );
                        link.clicks += 1;
                        wait_for_click_count(&app, link.id, link.clicks).await;
                        successful_unlocks += 1;
                    } else {
                        assert_eq!(
                            resp.status,
                            StatusCode::UNAUTHORIZED,
                            "seed={seed} step={step}"
                        );
                        assert!(!resp.body.contains(&link.target_url));
                    }
                }
            }

            // 8: Soft-delete link (frees quota slot and turns subsequent ops into 404).
            _ => {
                let key = *model
                    .links
                    .keys()
                    .nth(rng.usize(model.links.len()))
                    .expect("key");
                let link = model.links.get_mut(&key).expect("link");
                let resp = app
                    .send(delete_as(
                        &format!("/api/v1/urls/{}", link.id),
                        &owner_cookie,
                    ))
                    .await;
                if link.deleted {
                    assert_eq!(
                        resp.status,
                        StatusCode::NOT_FOUND,
                        "seed={seed} step={step}"
                    );
                } else {
                    assert_eq!(
                        resp.status,
                        StatusCode::NO_CONTENT,
                        "seed={seed} step={step}"
                    );
                    link.deleted = true;
                }
            }
        }
    }

    // Final count parity between RefModel and API listing.
    let list = app.get_as("/api/v1/urls?per_page=100", &owner_cookie).await;
    assert_eq!(list.status, StatusCode::OK);
    assert_eq!(
        list.json()["total"].as_u64(),
        Some(model.live_count() as u64),
        "seed={seed}: live count must match RefModel"
    );
    successful_unlocks
}

#[tokio::test]
async fn stateful_link_lifecycle_matches_reference_model() {
    let mut total_unlocks = 0usize;
    for seed in [4u64, 0x51A7_E001, 0x51A7_E002, 0x51A7_E003] {
        total_unlocks += run_model_sequence(seed, 35).await;
    }
    assert!(
        total_unlocks > 0,
        "stateful traces must exercise at least one successful password unlock"
    );
}
