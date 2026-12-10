//! Public, unauthenticated metadata endpoint.

use crate::routes::extract::Json;
use axum::extract::{Path, Query, State};
use serde::{Deserialize, Serialize};

use crate::error::{ApiError, AppError};
use crate::services::public_urls;
use crate::services::urls::UrlState;
use crate::state::AppState;

/// Optional `?domain=<hostname>` selector.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct PublicQuery {
    #[serde(default)]
    pub domain: Option<String>,
}

/// Metadata about a short link that is safe to expose without authentication.
///
/// The destination is deliberately absent: it is only revealed by following the
/// link (and by unlocking it when a password is set).
#[derive(Debug, Clone, Serialize)]
pub struct PublicUrlDto {
    pub domain: String,
    pub slug: String,
    pub title: Option<String>,
    pub has_password: bool,
    /// `direct` or `splash`: whether following the link renders an interstitial
    /// first. The splash copy itself is not exposed.
    pub redirect_mode: String,
    pub is_expired: bool,
    pub state: String,
}

/// `GET /api/v1/public/urls/{slug}?domain=<hostname>`
///
/// Without `domain` the default domain is used, which keeps callers that
/// predate multi-domain working for every link created on the default domain.
pub async fn show(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(query): Query<PublicQuery>,
) -> Result<Json<PublicUrlDto>, ApiError> {
    let Some((domain, url)) =
        public_urls::find_visible(&state.db, query.domain.as_deref(), &slug).await?
    else {
        return Err(ApiError(AppError::not_found()));
    };

    let url_state = url.state();
    let has_password = url.has_password();
    Ok(Json(PublicUrlDto {
        domain: domain.hostname,
        slug: url.slug,
        title: url.title,
        has_password,
        redirect_mode: url.redirect_mode,
        is_expired: matches!(url_state, UrlState::Expired | UrlState::LimitReached),
        state: url_state.as_str().to_string(),
    }))
}
