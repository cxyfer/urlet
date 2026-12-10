//! `/api/v1/admin/invites/**` — administrative invite management.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};

use crate::error::ApiError;
use crate::middleware::auth::{ClientInfo, CurrentUser};
use crate::routes::extract::Json;
use crate::services::groups as group_service;
use crate::services::invites::{self as invite_service, Invite};
use crate::services::time;
use crate::state::AppState;

use super::{context, require_admin};

#[derive(Debug, Clone, Deserialize)]
pub struct CreateInvitePayload {
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub group_id: Option<i64>,
    #[serde(default)]
    pub max_uses: Option<i64>,
    #[serde(default)]
    pub expires_at: Option<String>,
}

/// Invite representation, including the recoverable plaintext and share link
/// when this instance can still decrypt them.
#[derive(Debug, Clone, Serialize)]
pub struct InviteDto {
    pub id: i64,
    pub prefix: String,
    /// `null` for codes issued before sealed storage or after a secret change.
    pub code: Option<String>,
    /// Registration link prefilled with `code`; `null` when `code` is `null`
    /// or the invite is revoked, exhausted or expired.
    pub link: Option<String>,
    pub note: Option<String>,
    pub group_id: Option<i64>,
    pub group_name: Option<String>,
    pub created_by: Option<i64>,
    pub max_uses: i64,
    pub used_count: i64,
    pub remaining: i64,
    pub expires_at: Option<String>,
    pub status: String,
    pub created_at: String,
    pub usable: bool,
}

impl InviteDto {
    fn new(invite: &Invite, now: &str, code: Option<String>, base_url: &str) -> Self {
        let usable = invite.is_usable(now);
        // A link for a revoked, exhausted or expired code is guaranteed to
        // fail. Keep the code for history, but never hand clients a stale URL.
        let link = if usable {
            code.as_deref()
                .map(|code| invite_service::registration_link(base_url, code))
        } else {
            None
        };
        Self {
            id: invite.id,
            prefix: invite.code_prefix.clone(),
            code,
            link,
            note: invite.note.clone(),
            group_id: invite.group_id,
            group_name: None,
            created_by: invite.created_by,
            max_uses: invite.max_uses,
            used_count: invite.used_count,
            remaining: (invite.max_uses - invite.used_count).max(0),
            expires_at: invite.expires_at.clone(),
            status: invite.status.clone(),
            created_at: invite.created_at.clone(),
            usable,
        }
    }

    fn with_group_name(mut self, group_name: Option<String>) -> Self {
        self.group_name = group_name;
        self
    }
}

#[derive(Debug, Serialize)]
pub struct InviteList {
    pub items: Vec<InviteDto>,
}

#[derive(Debug, Serialize)]
pub struct CreatedInviteResponse {
    /// Plain invite code, also available from the list endpoint afterwards.
    pub code: String,
    /// Registration link that prefills `code`, or `null` when the new code is
    /// already unusable (for example, an expiry that elapses immediately).
    pub link: Option<String>,
    pub invite: InviteDto,
}

impl CreatedInviteResponse {
    fn new(code: String, invite: InviteDto) -> Self {
        let link = invite.link.clone();
        Self { code, link, invite }
    }
}

/// `GET /api/v1/admin/invites`
pub async fn list_invites(
    State(state): State<AppState>,
    CurrentUser { user, .. }: CurrentUser,
) -> Result<Response, ApiError> {
    require_admin(&user)?;
    let now = time::now_iso();
    let rows = invite_service::list_all(&state.db, 200, 0).await?;
    let group_names = group_service::name_map(&state.db).await?;
    let body = InviteList {
        items: rows
            .iter()
            .map(|row| {
                let group_name = row
                    .group_id
                    .and_then(|group_id| group_names.get(&group_id).cloned());
                let code = invite_service::reveal(state.config.secret.as_slice(), row);
                InviteDto::new(row, &now, code, &state.config.base_url).with_group_name(group_name)
            })
            .collect(),
    };
    Ok(crate::routes::no_store(Json(body).into_response()))
}

/// `POST /api/v1/admin/invites`
pub async fn create_invite(
    State(state): State<AppState>,
    client: ClientInfo,
    CurrentUser { user, .. }: CurrentUser,
    Json(payload): Json<CreateInvitePayload>,
) -> Result<Response, ApiError> {
    require_admin(&user)?;
    let created = context(&state, &client, &user)
        .create_invite(
            payload.note.as_deref(),
            payload.group_id,
            payload.max_uses,
            payload.expires_at.as_deref(),
        )
        .await?;
    let now = time::now_iso();
    let group_name = match created.invite.group_id {
        Some(group_id) => group_service::name_map(&state.db).await?.remove(&group_id),
        None => None,
    };
    let invite = InviteDto::new(
        &created.invite,
        &now,
        Some(created.plain_code.clone()),
        &state.config.base_url,
    )
    .with_group_name(group_name);
    let body = CreatedInviteResponse::new(created.plain_code, invite);
    Ok(crate::routes::no_store(
        (StatusCode::CREATED, Json(body)).into_response(),
    ))
}

/// `DELETE /api/v1/admin/invites/{id}`
pub async fn revoke_invite(
    State(state): State<AppState>,
    client: ClientInfo,
    CurrentUser { user, .. }: CurrentUser,
    Path(id): Path<i64>,
) -> Result<Response, ApiError> {
    require_admin(&user)?;
    context(&state, &client, &user).revoke_invite(id).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invite_dto_computes_usability() {
        let invite = Invite {
            id: 1,
            code_hash: "hash".into(),
            code_prefix: "ABCD".into(),
            code_sealed: None,
            note: None,
            group_id: None,
            created_by: Some(1),
            max_uses: 2,
            used_count: 2,
            expires_at: None,
            status: "active".into(),
            created_at: "2026-01-01T00:00:00.000Z".into(),
        };
        let dto = InviteDto::new(
            &invite,
            "2026-01-01T00:00:00.000Z",
            Some("K7M2QPX4RT".into()),
            "https://s.example.com",
        );
        assert_eq!(dto.remaining, 0);
        assert!(!dto.usable, "an exhausted invite is not usable");
        assert_eq!(dto.code.as_deref(), Some("K7M2QPX4RT"));
        assert!(dto.link.is_none(), "an exhausted code has no usable link");

        let mut fresh = invite.clone();
        fresh.used_count = 0;
        let dto = InviteDto::new(
            &fresh,
            "2026-01-01T00:00:00.000Z",
            Some("K7M2QPX4RT".into()),
            "https://s.example.com",
        );
        assert!(dto.usable);
        assert_eq!(
            dto.link.as_deref(),
            Some("https://s.example.com/app/register?invite=K7M2QPX4RT")
        );

        let mut expired = invite.clone();
        expired.used_count = 0;
        expired.expires_at = Some("2000-01-01T00:00:00.000Z".into());
        let dto = InviteDto::new(
            &expired,
            "2026-01-01T00:00:00.000Z",
            Some("K7M2QPX4RT".into()),
            "https://s.example.com",
        );
        assert!(!dto.usable);
        assert!(dto.link.is_none(), "an expired code has no usable link");
        let response = CreatedInviteResponse::new("K7M2QPX4RT".into(), dto);
        assert!(
            response.link.is_none(),
            "the top-level link must match the DTO's null link"
        );

        let mut revoked = fresh;
        revoked.status = "revoked".into();
        let dto = InviteDto::new(
            &revoked,
            "2026-01-01T00:00:00.000Z",
            Some("K7M2QPX4RT".into()),
            "https://s.example.com",
        );
        assert!(!dto.usable);
        assert!(dto.link.is_none(), "a revoked code has no usable link");
    }
}
