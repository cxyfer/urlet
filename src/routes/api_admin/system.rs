//! `/api/v1/admin/{themes,settings,audit,stats}` — instance settings, themes, audit log and stats.

use std::collections::HashMap;

use axum::extract::{Query, State};
use serde::{Deserialize, Serialize};

use crate::error::{ApiError, AppError};
use crate::middleware::auth::{ClientInfo, CurrentUser};
use crate::routes::dto::{Page, Pagination};
use crate::routes::extract::Json;
use crate::services::admin::{self, AuditFilter, AuditLog, SystemStats};
use crate::services::settings::ThemeSwitching;
use crate::services::theme as theme_service;
use crate::state::AppState;

use super::{clean, context, require_admin};

/// Query for the audit listing.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct AdminAuditQuery {
    #[serde(default, deserialize_with = "crate::routes::dto::optional_i64")]
    pub page: Option<i64>,
    #[serde(default, deserialize_with = "crate::routes::dto::optional_i64")]
    pub per_page: Option<i64>,
    #[serde(default)]
    pub action: Option<String>,
    #[serde(default)]
    pub target_type: Option<String>,
    #[serde(default, deserialize_with = "crate::routes::dto::optional_i64")]
    pub actor: Option<i64>,
}

/// Audit entry with parsed metadata.
#[derive(Debug, Clone, Serialize)]
pub struct AuditDto {
    pub id: i64,
    pub actor_user_id: Option<i64>,
    pub actor_role: Option<String>,
    pub action: String,
    pub target_type: Option<String>,
    pub target_id: Option<String>,
    pub metadata: Option<serde_json::Value>,
    pub created_at: String,
}

impl From<&AuditLog> for AuditDto {
    fn from(row: &AuditLog) -> Self {
        Self {
            id: row.id,
            actor_user_id: row.actor_user_id,
            actor_role: row.actor_role.clone(),
            action: row.action.clone(),
            target_type: row.target_type.clone(),
            target_id: row.target_id.clone(),
            metadata: row
                .metadata
                .as_deref()
                .and_then(|raw| serde_json::from_str(raw).ok()),
            created_at: row.created_at.clone(),
        }
    }
}

/// Theme entry returned by the admin API.
#[derive(Debug, Clone, Serialize)]
pub struct AdminThemeDto {
    pub key: String,
    pub name: String,
    pub description: String,
    pub enabled: bool,
    pub default: bool,
    /// `auto`, `light` or `dark`.
    pub appearance: String,
    pub dark_only: bool,
    pub light_only: bool,
    pub css_url: String,
    /// True for an administrator-uploaded stylesheet.
    pub custom: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct AdminThemesDto {
    pub themes: Vec<AdminThemeDto>,
    /// `all` or `admin`.
    pub switching: &'static str,
}

/// `PUT /api/v1/admin/themes` payload.
///
/// Every field is optional so a caller can change just the policy or just the
/// default. Omitted fields keep their stored value, matching the partial-update
/// convention of the rest of the admin API.
#[derive(Debug, Clone, Deserialize)]
pub struct UpdateThemesPayload {
    #[serde(default)]
    pub enabled: Option<Vec<String>>,
    #[serde(default)]
    pub default: Option<String>,
    #[serde(default)]
    pub switching: Option<String>,
}

/// `GET /api/v1/admin/themes`
pub async fn get_themes(
    State(state): State<AppState>,
    CurrentUser { user, .. }: CurrentUser,
) -> Result<Json<AdminThemesDto>, ApiError> {
    require_admin(&user)?;
    Ok(Json(themes_response(&state)))
}

/// `PUT /api/v1/admin/themes`
pub async fn put_themes(
    State(state): State<AppState>,
    client: ClientInfo,
    CurrentUser { user, .. }: CurrentUser,
    Json(payload): Json<UpdateThemesPayload>,
) -> Result<Json<AdminThemesDto>, ApiError> {
    require_admin(&user)?;

    let switching = match payload.switching.as_deref() {
        Some(raw) => {
            let value = raw.trim().to_ascii_lowercase();
            if value != "all" && value != "admin" {
                return Err(ApiError(AppError::validation(
                    "switching",
                    "switching must be 'all' or 'admin'",
                )));
            }
            Some(ThemeSwitching::parse(&value))
        }
        None => None,
    };

    // `enabled` and `default` stay optional: the service resolves them under
    // the same lock as the write, so a request that only changes the policy
    // cannot revert a catalogue update that committed in between.
    let applied = theme_service::update_selection(
        &state.db,
        &state.themes,
        &state.settings,
        payload.enabled.as_deref(),
        payload.default.as_deref(),
        switching,
        Some(user.id),
    )
    .await?;

    crate::services::audit::Audit::new(crate::services::audit::action::ADMIN_THEMES_UPDATED)
        .actor(user.id, &user.role)
        .target(crate::services::audit::target::THEMES, "catalogue")
        .metadata(serde_json::json!({
            "enabled": applied.enabled,
            "default": applied.default_key,
            "switching": applied.switching.as_str(),
        }))
        .ip_hash(client.ip_hash.clone())
        .record(&state.db)
        .await;

    Ok(Json(themes_response(&state)))
}

fn themes_response(state: &AppState) -> AdminThemesDto {
    AdminThemesDto {
        // The JSON API is English by contract; the web page localises the same
        // rows through the request language.
        themes: theme_service::admin_rows(&state.themes, crate::i18n::Lang::En)
            .into_iter()
            .map(|row| AdminThemeDto {
                key: row.key,
                name: row.name,
                description: row.description,
                enabled: row.is_enabled,
                default: row.is_default,
                appearance: row.appearance.as_str().to_string(),
                dark_only: row.is_dark_only,
                light_only: row.is_light_only,
                css_url: row.css_url,
                custom: row.is_custom,
            })
            .collect(),
        switching: state.settings.theme_switching().as_str(),
    }
}

/// `GET /api/v1/admin/settings`
pub async fn get_settings(
    State(state): State<AppState>,
    CurrentUser { user, .. }: CurrentUser,
) -> Result<Json<HashMap<String, String>>, ApiError> {
    require_admin(&user)?;
    Ok(Json(state.settings.snapshot()))
}

/// `PUT /api/v1/admin/settings`
pub async fn put_settings(
    State(state): State<AppState>,
    client: ClientInfo,
    CurrentUser { user, .. }: CurrentUser,
    Json(payload): Json<HashMap<String, String>>,
) -> Result<Json<HashMap<String, String>>, ApiError> {
    require_admin(&user)?;
    let values: Vec<(String, String)> = payload.into_iter().collect();
    context(&state, &client, &user)
        .update_settings(&values)
        .await?;
    Ok(Json(state.settings.snapshot()))
}

/// `GET /api/v1/admin/audit`
pub async fn audit(
    State(state): State<AppState>,
    CurrentUser { user, .. }: CurrentUser,
    Query(query): Query<AdminAuditQuery>,
) -> Result<Json<Page<AuditDto>>, ApiError> {
    require_admin(&user)?;
    let pagination = Pagination {
        page: query.page,
        per_page: query.per_page,
    };
    let filter = AuditFilter {
        action: clean(&query.action),
        target_type: clean(&query.target_type),
        actor_user_id: query.actor,
    };
    let (rows, total) = admin::audit_page(
        &state.db,
        &filter,
        pagination.per_page(),
        pagination.offset(),
    )
    .await?;
    let items = rows.iter().map(AuditDto::from).collect();
    Ok(Json(Page::new(
        items,
        pagination.page(),
        pagination.per_page(),
        total,
    )))
}

/// `GET /api/v1/admin/stats`
pub async fn stats(
    State(state): State<AppState>,
    client: ClientInfo,
    CurrentUser { user, .. }: CurrentUser,
) -> Result<Json<SystemStats>, ApiError> {
    require_admin(&user)?;
    Ok(Json(context(&state, &client, &user).system_stats().await?))
}
