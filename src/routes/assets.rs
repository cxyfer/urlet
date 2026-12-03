//! Embedded static assets.

use std::io::Read;

use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use flate2::read::GzDecoder;

use crate::assets;
use crate::db::custom_themes;
use crate::services::custom_theme;
use crate::state::AppState;

const CACHE: &str = "public, max-age=3600";

fn asset(content_type: &'static str, body: &'static str) -> Response {
    (
        [
            (header::CONTENT_TYPE, HeaderValue::from_static(content_type)),
            (header::CACHE_CONTROL, HeaderValue::from_static(CACHE)),
        ],
        body,
    )
        .into_response()
}

/// Whether the request's `Accept-Encoding` header allows `gzip`.
///
/// Matches `gzip` case-insensitively across comma-separated codings and treats
/// an explicit `q=0` (including `0.0`, `0.00`, `0.000`) or invalid `q` value
/// as refusing gzip.
fn accepts_gzip(headers: &HeaderMap) -> bool {
    for value in headers.get_all(header::ACCEPT_ENCODING) {
        let Ok(raw) = value.to_str() else {
            continue;
        };
        for item in raw.split(',') {
            let mut parts = item.split(';');
            let coding = parts.next().unwrap_or("").trim();
            if !coding.eq_ignore_ascii_case("gzip") {
                continue;
            }
            let mut accepted = true;
            for param in parts {
                if let Some((key, val)) = param.split_once('=') {
                    if key.trim().eq_ignore_ascii_case("q") {
                        accepted = val
                            .trim()
                            .parse::<f32>()
                            .ok()
                            .is_some_and(|q| q > 0.0 && q <= 1.0);
                    }
                }
            }
            return accepted;
        }
    }
    false
}

pub async fn css() -> Response {
    asset("text/css; charset=utf-8", assets::APP_CSS)
}

pub async fn js() -> Response {
    asset("application/javascript; charset=utf-8", assets::APP_JS)
}

/// Tiny blocking script used in `<head>` to apply a saved theme before paint.
pub async fn theme_js() -> Response {
    asset("application/javascript; charset=utf-8", assets::THEME_JS)
}

/// Shared chrome for the theme picker, loaded after the selected theme.
pub async fn theme_ui_css() -> Response {
    asset("text/css; charset=utf-8", assets::THEME_UI_CSS)
}

/// The vendored Scalar bundle that renders the API reference.
///
/// Stored pre-gzipped in the binary. Clients that accept `gzip` receive the
/// embedded bytes directly; others get an on-demand decompression so the ~5 MB
/// uncompressed bundle is never pinned in RAM.
pub async fn scalar_js(headers: HeaderMap) -> Response {
    if accepts_gzip(&headers) {
        return (
            [
                (
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/javascript; charset=utf-8"),
                ),
                (header::CONTENT_ENCODING, HeaderValue::from_static("gzip")),
                (header::VARY, HeaderValue::from_static("Accept-Encoding")),
                (header::CACHE_CONTROL, HeaderValue::from_static(CACHE)),
            ],
            assets::SCALAR_JS_GZ,
        )
            .into_response();
    }

    let body = match tokio::task::spawn_blocking(|| {
        let mut decoder = GzDecoder::new(assets::SCALAR_JS_GZ);
        let mut out = Vec::new();
        decoder.read_to_end(&mut out)?;
        Ok::<_, std::io::Error>(out)
    })
    .await
    {
        Ok(Ok(body)) => body,
        Ok(Err(err)) => {
            tracing::error!(error = %err, "cannot decompress embedded scalar bundle");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
        Err(err) => {
            tracing::error!(error = %err, "scalar decompression task failed");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };

    (
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/javascript; charset=utf-8"),
            ),
            (header::VARY, HeaderValue::from_static("Accept-Encoding")),
            (header::CACHE_CONTROL, HeaderValue::from_static(CACHE)),
        ],
        body,
    )
        .into_response()
}

/// The small script that mounts the reference from the page's data attributes.
pub async fn scalar_init_js() -> Response {
    asset(
        "application/javascript; charset=utf-8",
        assets::SCALAR_INIT_JS,
    )
}

/// One compiled-in theme stylesheet.
///
/// The key is matched against the fixed [`crate::services::theme::ThemeKey`]
/// list, never used as a filesystem path, so an arbitrary path cannot escape the
/// embedded asset set.
pub async fn theme_css(Path(key): Path<String>) -> Response {
    let body = match key.as_str() {
        // Verdant keeps the historical `/assets/app.css` URL in themes, but the
        // catalogue route stays complete for API consumers and preview links.
        "verdant" => assets::APP_CSS,
        "aurora" => assets::AURORA_CSS,
        "paper" => assets::PAPER_CSS,
        "signal" => assets::SIGNAL_CSS,
        "gilded" => assets::GILDED_CSS,
        "swiss" => assets::SWISS_CSS,
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    asset("text/css; charset=utf-8", body)
}

/// One administrator-uploaded theme stylesheet.
///
/// The database row is the authority for which key/version pairs exist; the
/// request path never becomes a file path directly. A missing file answers 404
/// (for example after a volume was detached), not a 500 with a path in it.
pub async fn custom_theme_css(State(state): State<AppState>, Path(key): Path<String>) -> Response {
    if !custom_theme::validate_key(&key) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let row = match custom_themes::find_by_key(&state.db, &key).await {
        Ok(Some(row)) => row,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(err) => {
            tracing::error!(error = %err, "cannot read custom theme metadata");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    let custom = match custom_theme::read_css(&state.config.themes_dir, &row).await {
        Ok(body) => body,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            tracing::warn!(key = %key, "custom theme stylesheet is missing from the volume");
            return StatusCode::NOT_FOUND.into_response();
        }
        // `read_css` reports a stored key or version that is not a safe path
        // component as `PermissionDenied`; that row cannot be served, and it is
        // a data problem, not a server failure.
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
            tracing::warn!(key = %key, "custom theme row has an unusable key or version");
            return StatusCode::NOT_FOUND.into_response();
        }
        Err(err) => {
            tracing::error!(error = %err, key = %key, "cannot read custom theme stylesheet");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    // Uploaded themes use the Verdant templates, so the base stylesheet is the
    // sensible starting point. Prepending it keeps a small colour override
    // usable and lets the upload win the cascade without forcing every author
    // to copy the whole design.
    let mut body = Vec::with_capacity(assets::APP_CSS.len() + custom.len() + 1);
    body.extend_from_slice(assets::APP_CSS.as_bytes());
    body.push(b'\n');
    body.extend_from_slice(&custom);
    (
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/css; charset=utf-8"),
            ),
            (header::CACHE_CONTROL, HeaderValue::from_static(CACHE)),
        ],
        body,
    )
        .into_response()
}

pub async fn favicon() -> Response {
    asset("image/svg+xml", assets::FAVICON)
}

/// Browsers still probe `/favicon.ico`; answer with the SVG so no 404 is logged.
pub async fn favicon_ico() -> Response {
    favicon().await
}
