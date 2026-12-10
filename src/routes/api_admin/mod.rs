//! `/api/v1/admin/**` — administrative JSON API.

mod domains;
mod groups;
mod invites;
mod system;
mod urls;
mod users;

pub use domains::{
    create_domain, delete_domain, list_domains, update_domain, AdminDomainDto, CreateDomainPayload,
    UpdateDomainPayload,
};
pub use groups::{
    create_group, delete_group, list_groups, update_group, AdminGroupsQuery, DeleteGroupQuery,
    GroupDto, GroupPayload,
};
pub use invites::{
    create_invite, list_invites, revoke_invite, CreateInvitePayload, CreatedInviteResponse,
    InviteDto, InviteList,
};
pub use system::{
    audit, get_settings, get_themes, put_settings, put_themes, stats, AdminAuditQuery,
    AdminThemeDto, AdminThemesDto, AuditDto, UpdateThemesPayload,
};
pub use urls::{delete_url, list_urls, update_url, AdminUrlsQuery, UpdateUrlPayload};
pub use users::{
    delete_user, list_users, reset_password, update_user, AdminUserDto, AdminUsersQuery,
    ResetPasswordPayload, UpdateUserPayload,
};

use crate::error::{ApiError, AppError};
use crate::middleware::auth::ClientInfo;
use crate::services::admin::AdminContext;
use crate::services::auth::User;
use crate::state::AppState;

fn context<'a>(state: &'a AppState, client: &'a ClientInfo, user: &'a User) -> AdminContext<'a> {
    AdminContext {
        pool: &state.db,
        config: &state.config,
        settings: &state.settings,
        actor: user,
        ip_hash: client.ip_hash.as_deref(),
        started_at: state.started_at,
    }
}

fn require_admin(user: &User) -> Result<(), ApiError> {
    if user.is_admin() {
        Ok(())
    } else {
        Err(ApiError(AppError::forbidden(
            "administrator privileges are required",
        )))
    }
}

fn clean(value: &Option<String>) -> Option<String> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}
