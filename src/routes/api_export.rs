//! `/api/v1/urls/export` and `/api/v1/urls/{id}/clicks/export`.

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::Response;
use serde::Deserialize;

use crate::error::{ApiError, AppError};
use crate::middleware::auth::CurrentUser;
use crate::services::export::{self, ExportFormat};
use crate::services::urls as url_service;
use crate::state::AppState;

/// Query parameters for export endpoints.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ExportQuery {
    #[serde(default)]
    pub format: Option<String>,
}

/// `GET /api/v1/urls/export`
pub async fn export_urls(
    State(state): State<AppState>,
    CurrentUser { user, .. }: CurrentUser,
    Query(query): Query<ExportQuery>,
) -> Result<Response, ApiError> {
    let format = ExportFormat::parse(query.format.as_deref())?;
    let filename = format!("urlet-urls.{}", format.extension());
    let body = export::stream_urls(state, user.id, format);
    download_response(body, format, &filename)
}

/// `GET /api/v1/urls/{id}/clicks/export`
pub async fn export_clicks(
    State(state): State<AppState>,
    CurrentUser { user, .. }: CurrentUser,
    Path(id): Path<i64>,
    Query(query): Query<ExportQuery>,
) -> Result<Response, ApiError> {
    let format = ExportFormat::parse(query.format.as_deref())?;
    let url = url_service::find_owned(&state.db, id, user.id)
        .await?
        .ok_or_else(|| ApiError(AppError::not_found()))?;
    let slug = export::safe_filename_slug(&url.slug, url.id);
    let filename = format!("urlet-clicks-{slug}.{}", format.extension());
    let body = export::stream_clicks(state.db.clone(), url.id, format);
    download_response(body, format, &filename)
}

fn download_response(
    body: Body,
    format: ExportFormat,
    filename: &str,
) -> Result<Response, ApiError> {
    let disposition = format!("attachment; filename=\"{filename}\"");
    let disposition_value = HeaderValue::from_str(&disposition).map_err(|err| {
        ApiError(AppError::internal(format!(
            "invalid filename header: {err}"
        )))
    })?;

    Response::builder()
        .status(StatusCode::OK)
        .header(
            header::CONTENT_TYPE,
            HeaderValue::from_static(format.content_type()),
        )
        .header(header::CONTENT_DISPOSITION, disposition_value)
        .header(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))
        .body(body)
        .map_err(|err| ApiError(AppError::internal(format!("export response failed: {err}"))))
}
