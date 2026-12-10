//! `/api/v1/admin/groups/**` — user group administration.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};

use crate::error::{ApiError, AppError};
use crate::middleware::auth::{ClientInfo, CurrentUser};
use crate::routes::dto::{Page, Pagination};
use crate::routes::extract::Json;
use crate::services::domains::DomainRegistry;
use crate::services::groups::{self as group_service, GroupDraft, UserGroup};
use crate::services::invite_quota::{usage_for, usage_map, InvitePeriod, InviteUsage};
use crate::services::redirect_mode::RedirectModePolicy;
use crate::services::time;
use crate::state::AppState;

use super::{context, require_admin};

/// Query for the admin group listing.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct AdminGroupsQuery {
    #[serde(default, deserialize_with = "crate::routes::dto::optional_i64")]
    pub page: Option<i64>,
    #[serde(default, deserialize_with = "crate::routes::dto::optional_i64")]
    pub per_page: Option<i64>,
}

/// Query for deleting a group.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct DeleteGroupQuery {
    #[serde(default, deserialize_with = "crate::routes::dto::optional_i64")]
    pub reassign_to: Option<i64>,
}

/// Group representation, including its live member count.
#[derive(Debug, Clone, Serialize)]
pub struct GroupDto {
    pub id: i64,
    pub name: String,
    pub description: Option<String>,
    pub max_urls: Option<i64>,
    pub max_api_tokens: Option<i64>,
    /// Invite codes per `invite_period`; `null` inherits the site setting and
    /// `0` means unlimited.
    pub max_invites: Option<i64>,
    pub invite_period: String,
    /// Whether the group's members may issue their own invite codes.
    pub allow_invites: bool,
    /// Issued invite codes in the current period.
    pub invites_used: i64,
    /// Slots left in the current period; `null` when unlimited.
    pub invites_remaining: Option<i64>,
    pub allow_custom_slug: bool,
    pub allow_password: bool,
    pub allow_expiry: bool,
    pub allow_max_clicks: bool,
    pub allow_tags: bool,
    pub allow_api_tokens: bool,
    pub allow_domain_selection: bool,
    /// `direct`, `splash` or `choice` for new links created by members.
    pub redirect_mode_policy: String,
    pub default_domain_id: Option<i64>,
    pub default_domain: Option<String>,
    pub restrict_domains: bool,
    pub allowed_domain_ids: Vec<i64>,
    pub allowed_domains: Vec<String>,
    pub is_default: bool,
    pub members: i64,
    pub created_at: String,
    pub updated_at: String,
}

impl GroupDto {
    fn new(
        group: &UserGroup,
        members: i64,
        allowed_domain_ids: &[i64],
        domains: &DomainRegistry,
        invite_usage: InviteUsage,
    ) -> Self {
        Self {
            id: group.id,
            name: group.name.clone(),
            description: group.description.clone(),
            max_urls: group.max_urls,
            max_api_tokens: group.max_api_tokens,
            max_invites: group.max_invites,
            invite_period: group.invite_period.clone(),
            allow_invites: group.allow_invites,
            invites_used: invite_usage.used,
            invites_remaining: invite_usage.remaining(),
            allow_custom_slug: group.allow_custom_slug,
            allow_password: group.allow_password,
            allow_expiry: group.allow_expiry,
            allow_max_clicks: group.allow_max_clicks,
            allow_tags: group.allow_tags,
            allow_api_tokens: group.allow_api_tokens,
            allow_domain_selection: group.allow_domain_selection,
            redirect_mode_policy: group.redirect_mode_policy.clone(),
            default_domain_id: group.default_domain_id,
            default_domain: group.default_domain_id.and_then(|id| domains.hostname(id)),
            restrict_domains: group.restrict_domains,
            allowed_domain_ids: allowed_domain_ids.to_vec(),
            allowed_domains: allowed_domain_ids
                .iter()
                .filter_map(|id| domains.hostname(*id))
                .collect(),
            is_default: group.is_default,
            members,
            created_at: group.created_at.clone(),
            updated_at: group.updated_at.clone(),
        }
    }
}

/// Group fields. `name` is required; other omitted fields keep their current
/// value on `PUT` and take the create defaults on `POST`.
#[derive(Debug, Clone, Deserialize)]
pub struct GroupPayload {
    pub name: String,
    /// `null` clears the description; omitting it keeps the current one.
    #[serde(default, deserialize_with = "crate::routes::dto::double_option")]
    pub description: Option<Option<String>>,
    /// `null` inherits the site-wide quota; omitting it keeps the current value.
    #[serde(default, deserialize_with = "crate::routes::dto::double_option")]
    pub max_urls: Option<Option<i64>>,
    #[serde(default, deserialize_with = "crate::routes::dto::double_option")]
    pub max_api_tokens: Option<Option<i64>>,
    /// `null` inherits the site-wide invite quota; omitting it keeps the value.
    #[serde(default, deserialize_with = "crate::routes::dto::double_option")]
    pub max_invites: Option<Option<i64>>,
    /// `day`, `week` or `month`; omitted keeps the current period.
    #[serde(default)]
    pub invite_period: Option<String>,
    #[serde(default)]
    pub allow_invites: Option<bool>,
    #[serde(default)]
    pub allow_custom_slug: Option<bool>,
    #[serde(default)]
    pub allow_password: Option<bool>,
    #[serde(default)]
    pub allow_expiry: Option<bool>,
    #[serde(default)]
    pub allow_max_clicks: Option<bool>,
    #[serde(default)]
    pub allow_tags: Option<bool>,
    #[serde(default)]
    pub allow_api_tokens: Option<bool>,
    #[serde(default)]
    pub allow_domain_selection: Option<bool>,
    /// `direct`, `splash` or `choice`; omitted keeps the current policy.
    #[serde(default)]
    pub redirect_mode_policy: Option<String>,
    /// `null` means the site-wide default; omitting it keeps the current value.
    #[serde(default, deserialize_with = "crate::routes::dto::double_option")]
    pub default_domain_id: Option<Option<i64>>,
    #[serde(default)]
    pub restrict_domains: Option<bool>,
    /// `null` or `[]` removes every allowlist row; omitting it keeps the current list.
    #[serde(default, deserialize_with = "crate::routes::dto::double_option")]
    pub domain_ids: Option<Option<Vec<i64>>>,
    #[serde(default)]
    pub is_default: Option<bool>,
}

impl GroupPayload {
    /// Build a validated draft. `existing` is `None` on create (omitted fields
    /// take the create defaults) and `Some` on update (omitted fields keep the
    /// current value, so a PUT cannot silently re-enable a disabled toggle).
    fn into_draft(self, existing: Option<&UserGroup>) -> Result<GroupDraft, ApiError> {
        let current = |value: Option<bool>, get: fn(&UserGroup) -> bool| {
            value.unwrap_or_else(|| existing.map(get).unwrap_or(true))
        };
        Ok(GroupDraft {
            name: self.name,
            description: match self.description {
                Some(value) => value,
                None => existing.and_then(|group| group.description.clone()),
            },
            max_urls: match self.max_urls {
                Some(value) => value,
                None => existing.and_then(|group| group.max_urls),
            },
            max_api_tokens: match self.max_api_tokens {
                Some(value) => value,
                None => existing.and_then(|group| group.max_api_tokens),
            },
            max_invites: match self.max_invites {
                Some(value) => value,
                None => existing.and_then(|group| group.max_invites),
            },
            invite_period: match self.invite_period {
                Some(value) => InvitePeriod::parse(&value).ok_or_else(|| {
                    ApiError::from(AppError::validation(
                        "invite_period",
                        "invite period must be day, week or month",
                    ))
                })?,
                None => existing
                    .and_then(|group| InvitePeriod::parse(&group.invite_period))
                    .unwrap_or_default(),
            },
            // Inviting is opt-in: unlike the other toggles, the create default
            // is false so a new group cannot hand out codes by accident.
            allow_invites: self
                .allow_invites
                .or_else(|| existing.map(|group| group.allow_invites))
                .unwrap_or(false),
            allow_custom_slug: current(self.allow_custom_slug, |group| group.allow_custom_slug),
            allow_password: current(self.allow_password, |group| group.allow_password),
            allow_expiry: current(self.allow_expiry, |group| group.allow_expiry),
            allow_max_clicks: current(self.allow_max_clicks, |group| group.allow_max_clicks),
            allow_tags: current(self.allow_tags, |group| group.allow_tags),
            allow_api_tokens: current(self.allow_api_tokens, |group| group.allow_api_tokens),
            allow_domain_selection: current(self.allow_domain_selection, |group| {
                group.allow_domain_selection
            }),
            redirect_mode_policy: match self.redirect_mode_policy {
                Some(value) => RedirectModePolicy::parse(&value).ok_or_else(|| {
                    ApiError::from(AppError::validation(
                        "redirect_mode_policy",
                        "redirect mode policy must be direct, splash or choice",
                    ))
                })?,
                None => existing
                    .map(|group| RedirectModePolicy::from_db(&group.redirect_mode_policy))
                    .unwrap_or_default(),
            },
            default_domain_id: match self.default_domain_id {
                Some(value) => value,
                None => existing.and_then(|group| group.default_domain_id),
            },
            restrict_domains: self
                .restrict_domains
                .or_else(|| existing.map(|group| group.restrict_domains))
                .unwrap_or(false),
            allowed_domain_ids: match self.domain_ids {
                None => None,
                Some(None) => Some(Vec::new()),
                Some(Some(ids)) => Some(ids),
            },
            make_default: self.is_default.unwrap_or(false),
        }
        .validate()?)
    }
}

/// `GET /api/v1/admin/groups`
pub async fn list_groups(
    State(state): State<AppState>,
    CurrentUser { user, .. }: CurrentUser,
    Query(query): Query<AdminGroupsQuery>,
) -> Result<Json<Page<GroupDto>>, ApiError> {
    require_admin(&user)?;
    let pagination = Pagination {
        page: query.page,
        per_page: query.per_page,
    };
    let rows = group_service::overview(&state.db).await?;
    let total = rows.len() as i64;
    let offset = usize::try_from(pagination.offset().max(0)).unwrap_or(usize::MAX);
    let limit = usize::try_from(pagination.per_page().max(0)).unwrap_or(usize::MAX);
    let groups: Vec<UserGroup> = rows.iter().map(|row| row.group.clone()).collect();
    let usage = usage_map(&state.db, &state.settings, &groups, time::now()).await?;
    let items = rows
        .iter()
        .skip(offset)
        .take(limit)
        .map(|row| {
            GroupDto::new(
                &row.group,
                row.members,
                &row.allowed_domain_ids,
                &state.domains,
                usage[&row.group.id],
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

/// `POST /api/v1/admin/groups`
pub async fn create_group(
    State(state): State<AppState>,
    client: ClientInfo,
    CurrentUser { user, .. }: CurrentUser,
    Json(payload): Json<GroupPayload>,
) -> Result<Response, ApiError> {
    require_admin(&user)?;
    let draft = payload.into_draft(None)?;
    let group = context(&state, &client, &user).create_group(draft).await?;
    let members = group_service::count_members(&state.db, group.id).await?;
    let allowed_domain_ids = group_service::domain_ids(&state.db, group.id).await?;
    let usage = usage_for(&state.db, &state.settings, Some(&group), time::now()).await?;
    Ok((
        StatusCode::CREATED,
        Json(GroupDto::new(
            &group,
            members,
            &allowed_domain_ids,
            &state.domains,
            usage,
        )),
    )
        .into_response())
}

/// `PUT /api/v1/admin/groups/{id}`
pub async fn update_group(
    State(state): State<AppState>,
    client: ClientInfo,
    CurrentUser { user, .. }: CurrentUser,
    Path(id): Path<i64>,
    Json(payload): Json<GroupPayload>,
) -> Result<Json<GroupDto>, ApiError> {
    require_admin(&user)?;
    let existing = group_service::find_by_id(&state.db, id)
        .await?
        .ok_or_else(AppError::not_found)?;
    let draft = payload.into_draft(Some(&existing))?;
    let group = context(&state, &client, &user)
        .update_group(id, draft)
        .await?;
    let members = group_service::count_members(&state.db, group.id).await?;
    let allowed_domain_ids = group_service::domain_ids(&state.db, group.id).await?;
    let usage = usage_for(&state.db, &state.settings, Some(&group), time::now()).await?;
    Ok(Json(GroupDto::new(
        &group,
        members,
        &allowed_domain_ids,
        &state.domains,
        usage,
    )))
}

/// `DELETE /api/v1/admin/groups/{id}?reassign_to={id}`
pub async fn delete_group(
    State(state): State<AppState>,
    client: ClientInfo,
    CurrentUser { user, .. }: CurrentUser,
    Path(id): Path<i64>,
    Query(query): Query<DeleteGroupQuery>,
) -> Result<Response, ApiError> {
    require_admin(&user)?;
    context(&state, &client, &user)
        .delete_group(id, query.reassign_to)
        .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}
