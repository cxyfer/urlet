//! `/api/v1/urls` — short link management for the authenticated user.

use crate::routes::extract::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};

use crate::db::urls::{AdminUrlFilter, UrlSort, UserUrlFilter};
use crate::db::{tags, urls};
use crate::error::{ApiError, AppError};
use crate::middleware::auth::{ClientInfo, CurrentUser};
use crate::routes::dto::{double_option, Page, Pagination, UrlDto};
use crate::routes::verify_captcha;
use crate::services::captcha::CaptchaFlow;
use crate::services::urls::{BulkAction, CreateInput, UpdateInput, UrlContext, MAX_BATCH_ITEMS};
use crate::state::AppState;

/// Query parameters for `GET /api/v1/urls`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ListQuery {
    #[serde(default)]
    pub page: Option<i64>,
    #[serde(default)]
    pub per_page: Option<i64>,
    #[serde(default)]
    pub q: Option<String>,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub sort: Option<String>,
}

impl ListQuery {
    fn pagination(&self) -> Pagination {
        Pagination {
            page: self.page,
            per_page: self.per_page,
        }
    }

    fn filter(&self) -> UserUrlFilter {
        UserUrlFilter {
            search: clean(&self.q),
            status: clean(&self.status),
            tag: clean(&self.tag),
            sort: UrlSort::parse(self.sort.as_deref()),
        }
    }
}

/// Body of `POST /api/v1/urls`.
#[derive(Debug, Clone, Deserialize)]
pub struct CreatePayload {
    pub target_url: String,
    /// Hostname of the target domain; omitted means the default domain.
    #[serde(default)]
    pub domain: Option<String>,
    #[serde(default)]
    pub slug: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub expires_at: Option<String>,
    #[serde(default)]
    pub max_clicks: Option<i64>,
    #[serde(default)]
    pub redirect_type: Option<i64>,
    /// `direct` or `splash`; omitted takes the group policy's default mode.
    #[serde(default)]
    pub redirect_mode: Option<String>,
    /// Splash countdown, 1-60 seconds (default 5).
    #[serde(default)]
    pub splash_delay_seconds: Option<i64>,
    #[serde(default)]
    pub splash_title: Option<String>,
    #[serde(default)]
    pub splash_message: Option<String>,
    /// Bot protection token. Only needed when the instance protects link
    /// creation and the caller authenticates with a session cookie; a Bearer
    /// API token is exempt. Optional in the schema either way.
    #[serde(default)]
    pub captcha_token: Option<String>,
}

impl CreatePayload {
    fn into_input(self) -> CreateInput {
        CreateInput {
            target_url: self.target_url,
            domain: self.domain,
            slug: self.slug,
            title: self.title,
            notes: self.notes,
            tags: self.tags,
            password: self.password,
            expires_at: self.expires_at,
            max_clicks: self.max_clicks,
            redirect_type: self.redirect_type,
            redirect_mode: self.redirect_mode,
            splash_delay_seconds: self.splash_delay_seconds,
            splash_title: self.splash_title,
            splash_message: self.splash_message,
        }
    }
}

/// Body of `POST /api/v1/urls/batch`.
#[derive(Debug, Clone, Deserialize)]
pub struct BatchCreatePayload {
    pub items: Vec<CreatePayload>,
    /// Bot protection token for session-cookie callers; Bearer tokens are exempt.
    #[serde(default)]
    pub captcha_token: Option<String>,
}

/// Per-item error inside [`BatchItemResult`].
#[derive(Debug, Clone, Serialize)]
pub struct BatchItemError {
    pub code: &'static str,
    pub message: String,
}

/// Per-item outcome inside [`BatchCreateResponse`].
#[derive(Debug, Clone, Serialize)]
pub struct BatchItemResult {
    pub index: usize,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<UrlDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<BatchItemError>,
}

/// Response of `POST /api/v1/urls/batch`.
#[derive(Debug, Clone, Serialize)]
pub struct BatchCreateResponse {
    pub created: usize,
    pub failed: usize,
    pub results: Vec<BatchItemResult>,
}

/// Body of `POST /api/v1/urls/bulk`.
#[derive(Debug, Clone, Deserialize)]
pub struct BulkPayload {
    pub action: String,
    pub ids: Vec<i64>,
    #[serde(default)]
    pub tag: Option<String>,
}

/// Response of `POST /api/v1/urls/bulk`.
#[derive(Debug, Clone, Serialize)]
pub struct BulkResponse {
    pub action: &'static str,
    pub affected: usize,
    pub skipped: usize,
}

/// Body of `PATCH /api/v1/urls/{id}`. Absent fields stay unchanged; explicit
/// `null` clears the field.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct UpdatePayload {
    #[serde(default)]
    pub target_url: Option<String>,
    #[serde(default)]
    pub domain: Option<String>,
    #[serde(default)]
    pub slug: Option<String>,
    #[serde(default, deserialize_with = "double_option")]
    pub title: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option")]
    pub notes: Option<Option<String>>,
    #[serde(default)]
    pub tags: Option<Vec<String>>,
    #[serde(default, deserialize_with = "double_option")]
    pub password: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option")]
    pub expires_at: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option")]
    pub max_clicks: Option<Option<i64>>,
    #[serde(default)]
    pub redirect_type: Option<i64>,
    #[serde(default)]
    pub redirect_mode: Option<String>,
    #[serde(default)]
    pub splash_delay_seconds: Option<i64>,
    #[serde(default, deserialize_with = "double_option")]
    pub splash_title: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option")]
    pub splash_message: Option<Option<String>>,
    #[serde(default)]
    pub status: Option<String>,
}

/// `GET /api/v1/urls`
pub async fn list(
    State(state): State<AppState>,
    CurrentUser { user, .. }: CurrentUser,
    Query(query): Query<ListQuery>,
) -> Result<Json<Page<UrlDto>>, ApiError> {
    let pagination = query.pagination();
    let filter = query.filter();
    let rows = urls::list_for_user(
        &state.db,
        user.id,
        &filter,
        pagination.per_page(),
        pagination.offset(),
    )
    .await?;
    let total = urls::count_for_user_filtered(&state.db, user.id, &filter).await?;

    let ids: Vec<i64> = rows.iter().map(|row| row.id).collect();
    let mut tag_map = tags::for_urls(&state.db, &ids).await?;
    let items = rows
        .iter()
        .map(|row| {
            let names = tag_map
                .remove(&row.id)
                .unwrap_or_default()
                .into_iter()
                .map(|tag| tag.name)
                .collect();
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

/// `POST /api/v1/urls`
///
/// Bot protection applies to the **browser session** path only. The endpoint
/// accepts two credentials, and they are not equally trusted:
///
/// * an `Authorization: Bearer ur_...` API token — exempt, because a script that
///   already holds a long lived credential issued from the account page is not
///   the threat a captcha guards against, and challenging it would break every
///   existing integration;
/// * a session cookie — challenged when `captcha_on_create` is on, exactly like
///   the HTML form. Without this, a signed-in robot could simply call the JSON
///   API with the cookie it already has and bypass the challenge on
///   `POST /app/urls`.
pub async fn create(
    State(state): State<AppState>,
    client: ClientInfo,
    CurrentUser { user, token_id, .. }: CurrentUser,
    Json(payload): Json<CreatePayload>,
) -> Result<Response, ApiError> {
    state
        .limiters
        .create_url
        .check(&user.id.to_string())
        .map_err(|retry| ApiError(AppError::rate_limited(retry)))?;

    // `token_id` is only set for Bearer authentication.
    if token_id.is_none() {
        verify_captcha(
            &state,
            &client,
            CaptchaFlow::Create,
            payload.captcha_token.as_deref(),
        )
        .await?;
    }

    let context = context(&state, &client, &user);
    let url = context.create(payload.into_input()).await?;

    let dto = to_dto(&state, &url).await?;
    Ok((StatusCode::CREATED, Json(dto)).into_response())
}

/// `POST /api/v1/urls/batch` — create up to 100 short links sequentially.
pub async fn batch_create(
    State(state): State<AppState>,
    client: ClientInfo,
    CurrentUser { user, token_id, .. }: CurrentUser,
    Json(payload): Json<BatchCreatePayload>,
) -> Result<Json<BatchCreateResponse>, ApiError> {
    if payload.items.is_empty() || payload.items.len() > MAX_BATCH_ITEMS {
        return Err(ApiError(AppError::bad_request(format!(
            "items must contain between 1 and {MAX_BATCH_ITEMS} entries"
        ))));
    }

    if token_id.is_none() {
        verify_captcha(
            &state,
            &client,
            CaptchaFlow::Create,
            payload.captcha_token.as_deref(),
        )
        .await?;
    }

    let context = context(&state, &client, &user);
    let user_key = user.id.to_string();
    let mut created = 0usize;
    let mut failed = 0usize;
    let mut results = Vec::with_capacity(payload.items.len());

    for (index, item) in payload.items.into_iter().enumerate() {
        if let Err(retry) = state.limiters.create_url.check(&user_key) {
            let err = AppError::rate_limited(retry);
            failed += 1;
            results.push(BatchItemResult {
                index,
                ok: false,
                url: None,
                error: Some(BatchItemError {
                    code: err.code(),
                    message: err.message(),
                }),
            });
            continue;
        }
        match context.create(item.into_input()).await {
            Ok(url) => {
                let dto = to_dto(&state, &url).await?;
                created += 1;
                results.push(BatchItemResult {
                    index,
                    ok: true,
                    url: Some(dto),
                    error: None,
                });
            }
            Err(err) => {
                failed += 1;
                results.push(BatchItemResult {
                    index,
                    ok: false,
                    url: None,
                    error: Some(BatchItemError {
                        code: err.code(),
                        message: err.message(),
                    }),
                });
            }
        }
    }

    Ok(Json(BatchCreateResponse {
        created,
        failed,
        results,
    }))
}

/// `POST /api/v1/urls/bulk` — apply one action across up to 100 owned links.
pub async fn bulk(
    State(state): State<AppState>,
    client: ClientInfo,
    CurrentUser { user, .. }: CurrentUser,
    Json(payload): Json<BulkPayload>,
) -> Result<Json<BulkResponse>, ApiError> {
    let action = BulkAction::parse(&payload.action).ok_or_else(|| {
        ApiError(AppError::bad_request(
            "action must be one of enable, disable, delete, add_tag, remove_tag",
        ))
    })?;

    let context = context(&state, &client, &user);
    let outcome = context
        .bulk(action, &payload.ids, payload.tag.as_deref())
        .await?;

    Ok(Json(BulkResponse {
        action: outcome.action.as_str(),
        affected: outcome.affected,
        skipped: outcome.skipped,
    }))
}

/// `GET /api/v1/urls/{id}`
pub async fn get(
    State(state): State<AppState>,
    CurrentUser { user, .. }: CurrentUser,
    Path(id): Path<i64>,
) -> Result<Json<UrlDto>, ApiError> {
    let url = urls::find_owned(&state.db, id, user.id)
        .await?
        .ok_or_else(|| ApiError(AppError::not_found()))?;
    Ok(Json(to_dto(&state, &url).await?))
}

/// `PATCH /api/v1/urls/{id}`
pub async fn update(
    State(state): State<AppState>,
    client: ClientInfo,
    CurrentUser { user, .. }: CurrentUser,
    Path(id): Path<i64>,
    Json(payload): Json<UpdatePayload>,
) -> Result<Json<UrlDto>, ApiError> {
    let context = context(&state, &client, &user);
    let existing = context.find_owned(id).await?;
    let updated = context
        .update(
            &existing,
            UpdateInput {
                target_url: payload.target_url,
                domain: payload.domain,
                slug: payload.slug,
                title: payload.title,
                notes: payload.notes,
                tags: payload.tags,
                password: payload.password,
                expires_at: payload.expires_at,
                max_clicks: payload.max_clicks,
                redirect_type: payload.redirect_type,
                redirect_mode: payload.redirect_mode,
                splash_delay_seconds: payload.splash_delay_seconds,
                splash_title: payload.splash_title,
                splash_message: payload.splash_message,
                status: payload.status,
            },
        )
        .await?;
    Ok(Json(to_dto(&state, &updated).await?))
}

/// `DELETE /api/v1/urls/{id}`
pub async fn delete(
    State(state): State<AppState>,
    client: ClientInfo,
    CurrentUser { user, .. }: CurrentUser,
    Path(id): Path<i64>,
) -> Result<Response, ApiError> {
    let context = context(&state, &client, &user);
    let existing = context.find_owned(id).await?;
    context.delete(&existing).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

fn context<'a>(
    state: &'a AppState,
    client: &'a ClientInfo,
    user: &'a crate::db::users::User,
) -> UrlContext<'a> {
    UrlContext {
        pool: &state.db,
        settings: &state.settings,
        actor: user,
        ip_hash: client.ip_hash.as_deref(),
        rng: state.rng.as_ref(),
    }
}

async fn to_dto(state: &AppState, url: &urls::Url) -> Result<UrlDto, ApiError> {
    let names = tags::for_url(&state.db, url.id)
        .await?
        .into_iter()
        .map(|tag| tag.name)
        .collect();
    Ok(UrlDto::new(
        url,
        &state.domain_hostname(url.domain_id),
        &state.config.base_scheme,
        names,
    ))
}

fn clean(value: &Option<String>) -> Option<String> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

/// Filters used by the administrative listing (shared with the admin routes).
pub fn admin_filter(
    search: &Option<String>,
    status: &Option<String>,
    user_id: Option<i64>,
    sort: &Option<String>,
) -> AdminUrlFilter {
    AdminUrlFilter {
        search: clean(search),
        status: clean(status),
        user_id,
        sort: UrlSort::parse(sort.as_deref()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn patch_payload_distinguishes_absent_from_null() {
        let untouched: UpdatePayload = serde_json::from_value(json!({})).expect("empty patch");
        assert!(untouched.title.is_none(), "absent means unchanged");
        assert!(untouched.password.is_none());

        let cleared: UpdatePayload =
            serde_json::from_value(json!({ "title": null, "password": null }))
                .expect("clear patch");
        assert_eq!(cleared.title, Some(None), "null means clear");
        assert_eq!(cleared.password, Some(None));

        let set: UpdatePayload =
            serde_json::from_value(json!({ "title": "Hello", "max_clicks": 5 }))
                .expect("set patch");
        assert_eq!(set.title, Some(Some("Hello".to_string())));
        assert_eq!(set.max_clicks, Some(Some(5)));
    }

    #[test]
    fn list_query_cleans_blank_filters() {
        let query = ListQuery {
            q: Some("   ".to_string()),
            tag: None,
            ..Default::default()
        };
        assert!(query.filter().search.is_none());
        let query = ListQuery {
            q: Some(" promo ".to_string()),
            ..Default::default()
        };
        assert_eq!(query.filter().search.as_deref(), Some("promo"));
    }
}
