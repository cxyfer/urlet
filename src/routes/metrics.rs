//! Opt-in Prometheus scrape endpoint (`GET /metrics`).

use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::db;
use crate::error::AppError;
use crate::middleware::auth::bearer_token_from_headers;
use crate::services::metrics::DbMetricsSnapshot;
use crate::state::AppState;

const PROMETHEUS_CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";

/// `GET /metrics`
pub async fn metrics(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !state.config.metrics_enabled {
        return AppError::NotFound.into_response();
    }

    if let Some(expected) = state.config.metrics_token.as_deref() {
        let authorized = bearer_token_from_headers(&headers)
            .as_deref()
            .is_some_and(|provided| constant_time_token_eq(provided, expected));
        if !authorized {
            return (
                StatusCode::UNAUTHORIZED,
                [
                    (header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer")),
                    (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
                ],
                "unauthorized\n",
            )
                .into_response();
        }
    }

    let snapshot = collect_db_snapshot(&state).await;
    let body = state
        .metrics
        .render_with_queue(snapshot, state.clicks.queue_depth());
    (
        StatusCode::OK,
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static(PROMETHEUS_CONTENT_TYPE),
            ),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
        ],
        body,
    )
        .into_response()
}

/// Compare two bearer tokens in constant time without leaking token length.
fn constant_time_token_eq(provided: &str, expected: &str) -> bool {
    let a = Sha256::digest(provided.as_bytes());
    let b = Sha256::digest(expected.as_bytes());
    bool::from(a.ct_eq(&b))
}

async fn collect_db_snapshot(state: &AppState) -> DbMetricsSnapshot {
    let url_counts = match db::urls::metrics_counts(&state.db).await {
        Ok(counts) => counts,
        Err(err) => {
            tracing::warn!(error = %err, "metrics url count query failed");
            return DbMetricsSnapshot {
                up: false,
                urls_active: 0,
                urls_total: 0,
                users_total: 0,
            };
        }
    };
    let users_total = match db::users::count(&state.db).await {
        Ok(count) => count,
        Err(err) => {
            tracing::warn!(error = %err, "metrics user count query failed");
            return DbMetricsSnapshot {
                up: false,
                urls_active: 0,
                urls_total: 0,
                users_total: 0,
            };
        }
    };
    DbMetricsSnapshot {
        up: true,
        urls_total: url_counts.0,
        urls_active: url_counts.1,
        users_total,
    }
}
