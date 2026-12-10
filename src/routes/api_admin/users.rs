//! `/api/v1/admin/users/**` — user account administration.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Deserializer, Serialize};

use crate::error::ApiError;
use crate::middleware::auth::{ClientInfo, CurrentUser};
use crate::routes::dto::{Page, Pagination, UserDto};
use crate::routes::extract::Json;
use crate::services::admin::{self, UserFilter};
use crate::services::groups as group_service;
use crate::state::AppState;

use super::{clean, context, require_admin};

/// Query for the admin user listing.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct AdminUsersQuery {
    #[serde(default, deserialize_with = "crate::routes::dto::optional_i64")]
    pub page: Option<i64>,
    #[serde(default, deserialize_with = "crate::routes::dto::optional_i64")]
    pub per_page: Option<i64>,
    #[serde(default)]
    pub q: Option<String>,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default, deserialize_with = "crate::routes::dto::optional_i64")]
    pub group_id: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateUserPayload {
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
    /// Absent = unchanged, `null` = ungroup (site defaults apply), a value = assign.
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub group_id: Option<Option<i64>>,
}

/// Distinguish "field absent" (`None`) from an explicit JSON `null` (`Some(None)`).
fn deserialize_double_option<'de, D>(deserializer: D) -> Result<Option<Option<i64>>, D::Error>
where
    D: Deserializer<'de>,
{
    Option::<i64>::deserialize(deserializer).map(Some)
}

#[derive(Debug, Clone, Deserialize)]
pub struct ResetPasswordPayload {
    pub new_password: String,
}

/// User plus the number of links they own.
#[derive(Debug, Clone, Serialize)]
pub struct AdminUserDto {
    #[serde(flatten)]
    pub user: UserDto,
    pub link_count: i64,
    pub group_name: Option<String>,
}

/// `GET /api/v1/admin/users`
pub async fn list_users(
    State(state): State<AppState>,
    CurrentUser { user, .. }: CurrentUser,
    Query(query): Query<AdminUsersQuery>,
) -> Result<Json<Page<AdminUserDto>>, ApiError> {
    require_admin(&user)?;
    let pagination = Pagination {
        page: query.page,
        per_page: query.per_page,
    };
    let filter = UserFilter {
        search: clean(&query.q),
        role: clean(&query.role),
        status: clean(&query.status),
        group_id: query.group_id,
    };

    let rows = admin::list_users(
        &state.db,
        &filter,
        pagination.per_page(),
        pagination.offset(),
    )
    .await?;
    let total = admin::count_users(&state.db, &filter).await?;
    let counts = admin::link_counts(&state.db).await?;
    let group_names = group_service::name_map(&state.db).await?;

    let items = rows
        .iter()
        .map(|row| AdminUserDto {
            user: UserDto::from(row),
            link_count: counts.get(&row.id).copied().unwrap_or(0),
            group_name: row
                .group_id
                .and_then(|group_id| group_names.get(&group_id).cloned()),
        })
        .collect();

    Ok(Json(Page::new(
        items,
        pagination.page(),
        pagination.per_page(),
        total,
    )))
}

/// `PATCH /api/v1/admin/users/{id}`
pub async fn update_user(
    State(state): State<AppState>,
    client: ClientInfo,
    CurrentUser { user, .. }: CurrentUser,
    Path(id): Path<i64>,
    Json(payload): Json<UpdateUserPayload>,
) -> Result<Json<UserDto>, ApiError> {
    require_admin(&user)?;
    let context = context(&state, &client, &user);
    let updated = context
        .update_user(
            id,
            payload.role.as_deref(),
            payload.status.as_deref(),
            payload.group_id,
            payload.display_name.as_deref().map(Some),
        )
        .await?;
    Ok(Json(UserDto::from(&updated)))
}

/// `POST /api/v1/admin/users/{id}/password`
pub async fn reset_password(
    State(state): State<AppState>,
    client: ClientInfo,
    CurrentUser { user, .. }: CurrentUser,
    Path(id): Path<i64>,
    Json(payload): Json<ResetPasswordPayload>,
) -> Result<Response, ApiError> {
    require_admin(&user)?;
    context(&state, &client, &user)
        .reset_password(id, &payload.new_password)
        .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `DELETE /api/v1/admin/users/{id}`
pub async fn delete_user(
    State(state): State<AppState>,
    client: ClientInfo,
    CurrentUser { user, .. }: CurrentUser,
    Path(id): Path<i64>,
) -> Result<Response, ApiError> {
    require_admin(&user)?;
    context(&state, &client, &user).delete_user(id).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}
