//! Router construction, bootstrap and the serving entry point.

use std::net::SocketAddr;

use axum::routing::get;
use axum::Router;
use tokio::net::TcpListener;

use crate::config::Config;
use crate::db;
use crate::db::users::NewUser;
use crate::error::{AppError, Result};
use crate::middleware;
use crate::routes;
use crate::services::settings::{PublicCreateAccess, Settings};
use crate::services::{auth, password};
use crate::state::AppState;

/// Build the complete application router. Used by the server and by tests.
pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(routes::health::health))
        .route("/healthz", get(routes::health::health))
        .route("/metrics", get(routes::metrics::metrics))
        .route("/assets/app.css", get(routes::assets::css))
        .route("/assets/app.js", get(routes::assets::js))
        .route("/assets/theme.js", get(routes::assets::theme_js))
        .route("/assets/theme-ui.css", get(routes::assets::theme_ui_css))
        .route("/assets/themes/{key}", get(routes::assets::theme_css))
        .route(
            "/assets/custom-themes/{key}",
            get(routes::assets::custom_theme_css),
        )
        .route(
            "/assets/link-previews/{key}",
            get(routes::previews::public_image),
        )
        .route("/assets/favicon.svg", get(routes::assets::favicon))
        // The host gate lets both root favicon paths through and `RESERVED` keeps
        // them out of the slug space, so each needs a real route: a path that
        // falls through to `/{slug}` has no `HostContext` and answers 500.
        .route("/favicon.svg", get(routes::assets::favicon))
        .route("/favicon.ico", get(routes::assets::favicon_ico))
        // The API reference the instance serves about itself. `/docs` is a
        // static segment, so axum matches it before the `/{slug}` catch-all;
        // `services::slug::RESERVED` keeps a short link from claiming it.
        .route("/docs", get(routes::docs::page))
        .route("/docs/openapi.json", get(routes::docs::spec_en))
        .route("/docs/openapi.zh-TW.json", get(routes::docs::spec_zh_tw))
        .route("/assets/scalar.js", get(routes::assets::scalar_js))
        .route(
            "/assets/scalar-init.js",
            get(routes::assets::scalar_init_js),
        )
        .route(
            "/",
            get(routes::pages::home::home).post(routes::public_urls::create_form),
        )
        .nest("/app", routes::pages::router())
        .route("/{slug}", get(routes::redirect::redirect))
        .route(
            "/{slug}/unlock",
            axum::routing::post(routes::redirect::unlock_link),
        )
        .nest("/api/v1", routes::api::router())
        .fallback(routes::not_found)
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            middleware::csrf::csrf_protect,
        ))
        // Host policy sits inside security headers / request logging (so its
        // 404s and 308s are still logged and hardened) but outside CSRF (so an
        // extra domain is rejected before any form parsing).
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            middleware::domain::domain_gate,
        ))
        // Inside security headers and the request log, so a refused URL is
        // still hardened and logged.
        .layer(axum::middleware::from_fn(middleware::reject_nul))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            middleware::security::security_headers,
        ))
        .layer(axum::middleware::from_fn(middleware::request_id))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            middleware::http_metrics,
        ))
        // Inside the locale layer so theme names can be translated, and inside
        // the auth extractors so a page can still decide whether to show the
        // picker. The task local is readable by error pages too.
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            middleware::theme::theme,
        ))
        // Outermost: every handler, and every error response rendered by
        // `AppError::into_response`, runs with the request language installed.
        .layer(axum::middleware::from_fn(middleware::locale::locale))
        .with_state(state)
}

/// Idempotent start-up work: domains, settings and bootstrap admin.
pub async fn bootstrap(state: &AppState) -> Result<()> {
    let host = state.config.base_host.clone();
    db::domains::ensure_canonical(&state.db, &host)
        .await
        .map_err(|err| AppError::internal(format!("cannot seed canonical domain: {err}")))?;

    let seeded = db::domains::seed_env(&state.db, &state.config.extra_domains)
        .await
        .map_err(|err| AppError::internal(format!("cannot seed URLET_DOMAINS: {err}")))?;
    if seeded > 0 {
        tracing::info!(seeded, "seeded extra domains from URLET_DOMAINS");
    }

    if state.config.extra_domains_declared {
        let detached = db::domains::detach_env(&state.db, &state.config.extra_domains)
            .await
            .map_err(|err| {
                AppError::internal(format!("cannot detach removed URLET_DOMAINS: {err}"))
            })?;
        if detached > 0 {
            tracing::info!(
                detached,
                "detached domains that are no longer listed in URLET_DOMAINS"
            );
        }
    }

    state
        .domains
        .reload(&state.db)
        .await
        .map_err(|err| AppError::internal(format!("cannot load domains: {err}")))?;

    db::settings::ensure_defaults(&state.db)
        .await
        .map_err(|err| AppError::internal(format!("cannot seed settings: {err}")))?;

    let mut theme_keys: Vec<String> = crate::services::theme::ALL
        .iter()
        .map(|key| key.key().to_string())
        .collect();
    // An upload registers both rows in one transaction, but reconcile here as
    // well so an upgrade or a restored database always has the catalogue row.
    theme_keys.extend(
        db::custom_themes::keys(&state.db)
            .await
            .map_err(|err| AppError::internal(format!("cannot load custom themes: {err}")))?,
    );
    let theme_key_refs: Vec<&str> = theme_keys.iter().map(String::as_str).collect();
    db::themes::ensure_defaults(
        &state.db,
        &theme_key_refs,
        crate::services::theme::ThemeKey::Verdant.key(),
    )
    .await
    .map_err(|err| AppError::internal(format!("cannot seed themes: {err}")))?;

    // The stylesheet directory lives on the persistent volume. Creating it at
    // startup makes the failure obvious instead of leaving a 500 on the first
    // upload.
    std::fs::create_dir_all(&state.config.themes_dir).map_err(|err| {
        AppError::internal(format!(
            "cannot create theme directory {}: {err}",
            state.config.themes_dir.display()
        ))
    })?;

    state
        .themes
        .reload(&state.db)
        .await
        .map_err(|err| AppError::internal(format!("cannot load themes: {err}")))?;

    bootstrap_admin(state).await?;
    warn_about_first_user(state).await?;
    warn_about_shadowed_reference_slug(state).await?;
    Ok(())
}

/// Create or promote the administrator configured through the environment.
async fn bootstrap_admin(state: &AppState) -> Result<()> {
    let (Some(email), Some(plain_password)) = (
        state.config.admin_email.clone(),
        state.config.admin_password.clone(),
    ) else {
        return Ok(());
    };

    auth::validate_email(&email)?;
    let email_normalized = auth::normalize_email(&email);

    match db::users::find_by_email(&state.db, &email_normalized)
        .await
        .map_err(AppError::from)?
    {
        Some(existing) => {
            // The reserved Guest account can never sign in, so promoting it would
            // lock the operator out of the account they configured.
            if existing.is_system {
                tracing::error!("URLET_ADMIN_EMAIL names the reserved system account; ignoring it");
                return Ok(());
            }
            if !existing.is_admin() || existing.status != "active" {
                db::users::set_role_status(&state.db, existing.id, "admin", "active")
                    .await
                    .map_err(AppError::from)?;
                tracing::info!(
                    user_id = existing.id,
                    "bootstrap account promoted to administrator"
                );
            }
        }
        None => {
            let password_hash = password::hash(&plain_password)?;
            let group_id = db::user_groups::default_id(&state.db)
                .await
                .map_err(AppError::from)?;
            let user_id = db::users::create(
                &state.db,
                &NewUser {
                    email: email.clone(),
                    email_normalized,
                    password_hash,
                    display_name: Some("Administrator".to_string()),
                    role: "admin".to_string(),
                    group_id,
                },
            )
            .await
            .map_err(AppError::from)?;
            tracing::info!(user_id, email = %email, "bootstrap administrator created");
        }
    }
    Ok(())
}

/// Report short links that the API reference page now shadows.
///
/// `/docs` is a static segment and therefore matches before the `/{slug}`
/// catch-all, so a link created before this release can no longer be reached
/// through its short URL. Nothing is renamed or deleted here: the row belongs to
/// its owner, and only the owner can decide what to do with it.
async fn warn_about_shadowed_reference_slug(state: &AppState) -> Result<()> {
    let shadowed = db::urls::count_live_with_slug(&state.db, "docs")
        .await
        .map_err(AppError::from)?;
    if shadowed > 0 {
        tracing::warn!(
            links = shadowed,
            "live short links use the slug 'docs', which the API reference page now serves; \
             those links stay unreachable until their owners rename them"
        );
    }
    Ok(())
}

/// Point out the obvious foot-gun: a closed instance with no accounts.
async fn warn_about_first_user(state: &AppState) -> Result<()> {
    let users = db::users::count(&state.db).await.map_err(AppError::from)?;
    if users == 0
        && !state
            .settings
            .registration_mode()
            .allows_public_registration()
    {
        tracing::warn!(
            mode = state.settings.registration_mode().as_str(),
            "no accounts exist and registration is not open; set URLET_ADMIN_EMAIL and \
             URLET_ADMIN_PASSWORD or open registration"
        );
    }

    // The public form can only create a link when the reserved Guest account
    // exists. Migration 15 skips creating it in the pathological case where the
    // address already belongs to somebody, so report it rather than letting
    // every visitor run into a 500.
    if state.settings.public_create_access() == PublicCreateAccess::Guest
        && db::users::find_system(&state.db)
            .await
            .map_err(AppError::from)?
            .is_none()
    {
        tracing::error!(
            "the public shortener is open to visitors but the reserved Guest account is \
             missing; anonymous creation will fail"
        );
    }
    Ok(())
}

/// Periodic housekeeping: stale sessions, expired attempts and retention.
fn spawn_maintenance(state: AppState) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(std::time::Duration::from_secs(6 * 3600));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            match crate::services::admin::run_maintenance(&state.db, &state.settings).await {
                Ok(_) => {
                    state
                        .metrics
                        .record_maintenance_success(state.clock.now_utc().unix_timestamp());
                }
                Err(err) => {
                    tracing::warn!(error = %err, "maintenance pass failed");
                }
            }
        }
    });
}

/// Run migrations, bootstrap and serve until SIGINT/SIGTERM.
pub async fn serve(config: Config) -> Result<()> {
    let pool = db::init(&config).await?;
    let settings = Settings::load(&pool, &config).await?;
    let bind = config.bind;
    let base_url = config.base_url.clone();
    let database = db::redacted_url(&config.database_url).into_owned();
    let state = AppState::new(config, pool, settings);
    bootstrap(&state).await?;
    spawn_maintenance(state.clone());

    let listener = TcpListener::bind(bind)
        .await
        .map_err(|err| AppError::internal(format!("cannot bind {bind}: {err}")))?;
    let local = listener
        .local_addr()
        .map_err(|err| AppError::internal(format!("cannot read local addr: {err}")))?;

    tracing::info!(
        version = crate::VERSION,
        %local,
        %base_url,
        %database,
        registration = state.settings.registration_mode().as_str(),
        "urlet is listening"
    );

    axum::serve(
        listener,
        build_router(state).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await
    .map_err(|err| AppError::internal(format!("server error: {err}")))?;

    tracing::info!("shutdown complete");
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
    tracing::info!("shutdown signal received");
}
