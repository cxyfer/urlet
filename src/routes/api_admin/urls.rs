//! `/api/v1/admin/urls/**` — site-wide link moderation.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use crate::error::{ApiError, AppError};
use crate::middleware::auth::{ClientInfo, CurrentUser};
use crate::routes::dto::{Page, Pagination, UrlDto};
use crate::routes::extract::Json;
use crate::services::admin;
use crate::services::urls::{self as url_service, AdminUrlFilter, UrlSort};
use crate::state::AppState;

use super::{clean, context, require_admin};

/// Query for the admin link listing.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct AdminUrlsQuery {
    #[serde(default, deserialize_with = "crate::routes::dto::optional_i64")]
    pub page: Option<i64>,
    #[serde(default, deserialize_with = "crate::routes::dto::optional_i64")]
    pub per_page: Option<i64>,
    #[serde(default)]
    pub q: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default, deserialize_with = "crate::routes::dto::optional_i64")]
    pub user_id: Option<i64>,
    #[serde(default)]
    pub sort: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct UpdateUrlPayload {
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub redirect_type: Option<i64>,
}

/// `GET /api/v1/admin/urls`
pub async fn list_urls(
    State(state): State<AppState>,
    CurrentUser { user, .. }: CurrentUser,
    Query(query): Query<AdminUrlsQuery>,
) -> Result<Json<Page<UrlDto>>, ApiError> {
    require_admin(&user)?;
    let pagination = Pagination {
        page: query.page,
        per_page: query.per_page,
    };
    let filter = AdminUrlFilter {
        search: clean(&query.q),
        status: clean(&query.status),
        user_id: query.user_id,
        sort: UrlSort::parse(query.sort.as_deref()),
    };

    let (rows, total) = admin::list_all_urls(
        &state.db,
        &filter,
        pagination.per_page(),
        pagination.offset(),
    )
    .await?;
    let ids: Vec<i64> = rows.iter().map(|row| row.id).collect();
    let mut tag_map = url_service::tag_names_for_urls(&state.db, &ids).await?;

    let items = rows
        .iter()
        .map(|row| {
            let names = tag_map.remove(&row.id).unwrap_or_default();
            UrlDto::new(
                row,
                &state.domain_hostname(row.domain_id),
                &state.config.base_scheme,
                names,
            )
        })
        .collect();

    Ok(Json(Page::new(
        items,
        pagination.page(),
        pagination.per_page(),
        total,
    )))
}

/// `PATCH /api/v1/admin/urls/{id}`
pub async fn update_url(
    State(state): State<AppState>,
    client: ClientInfo,
    CurrentUser { user, .. }: CurrentUser,
    Path(id): Path<i64>,
    Json(payload): Json<UpdateUrlPayload>,
) -> Result<Json<UrlDto>, ApiError> {
    require_admin(&user)?;
    context(&state, &client, &user)
        .update_url(id, payload.status.as_deref(), payload.redirect_type)
        .await?;
    let url = url_service::find_by_id(&state.db, id)
        .await?
        .ok_or_else(|| ApiError(AppError::not_found()))?;
    let names = url_service::tag_names_for_url(&state.db, url.id).await?;
    Ok(Json(UrlDto::new(
        &url,
        &state.domain_hostname(url.domain_id),
        &state.config.base_scheme,
        names,
    )))
}

/// `DELETE /api/v1/admin/urls/{id}`
pub async fn delete_url(
    State(state): State<AppState>,
    client: ClientInfo,
    CurrentUser { user, .. }: CurrentUser,
    Path(id): Path<i64>,
) -> Result<Response, ApiError> {
    require_admin(&user)?;
    context(&state, &client, &user).delete_url(id).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}
