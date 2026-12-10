//! `urls` table.

use crate::db::Pool;
use sqlx::FromRow;

use crate::model::{
    time, LinkStatus, RedirectMode, RedirectType, SplashDelay, ValidSlug, ValidatedTargetUrl,
};

#[derive(Debug, Clone, FromRow)]
pub struct Url {
    pub id: i64,
    pub user_id: i64,
    pub domain_id: i64,
    pub slug: String,
    pub target_url: String,
    pub title: Option<String>,
    pub notes: Option<String>,
    pub password_hash: Option<String>,
    pub expires_at: Option<String>,
    pub max_clicks: Option<i64>,
    pub click_count: i64,
    pub unique_click_count: i64,
    pub redirect_type: i64,
    /// `direct` or `splash`; see [`crate::services::redirect_mode`].
    pub redirect_mode: String,
    /// Countdown of the splash page, in seconds.
    pub splash_delay_seconds: i64,
    /// Optional custom splash heading; `NULL` uses the localised default.
    pub splash_title: Option<String>,
    /// Optional custom splash message; `NULL` uses the localised default.
    pub splash_message: Option<String>,
    pub status: String,
    /// Set while an administrator holds the link disabled; the owner cannot
    /// re-enable it until an administrator enables it again.
    pub admin_disabled_at: Option<String>,
    pub is_custom_slug: i64,
    pub last_clicked_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub deleted_at: Option<String>,
}

/// Lifecycle state of a short link, derived from its columns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UrlState {
    Active,
    Expired,
    LimitReached,
    Disabled,
    Deleted,
}

impl UrlState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Expired => "expired",
            Self::LimitReached => "limit_reached",
            Self::Disabled => "disabled",
            Self::Deleted => "deleted",
        }
    }

    /// Only `Active` links redirect.
    pub fn is_reachable(self) -> bool {
        matches!(self, Self::Active)
    }
}

impl Url {
    pub fn has_password(&self) -> bool {
        self.password_hash
            .as_deref()
            .map(|hash| !hash.is_empty())
            .unwrap_or(false)
    }

    /// An administrator disabled the link and the owner may not lift it.
    pub fn is_admin_locked(&self) -> bool {
        self.admin_disabled_at.is_some()
    }

    pub fn is_custom(&self) -> bool {
        self.is_custom_slug == 1
    }

    /// Derive the current state at `now` (an ISO timestamp).
    pub fn state_at(&self, now: &str) -> UrlState {
        if self.deleted_at.is_some() {
            return UrlState::Deleted;
        }
        if self.status != "active" {
            return UrlState::Disabled;
        }
        if let Some(expires_at) = self.expires_at.as_deref() {
            if expires_at <= now {
                return UrlState::Expired;
            }
        }
        if let Some(max_clicks) = self.max_clicks {
            if self.click_count >= max_clicks {
                return UrlState::LimitReached;
            }
        }
        UrlState::Active
    }

    pub fn state(&self) -> UrlState {
        self.state_at(&time::now_iso())
    }

    pub fn is_expired(&self) -> bool {
        matches!(self.state(), UrlState::Expired | UrlState::LimitReached)
    }
}

/// Fields required to create a short link.
#[derive(Debug, Clone)]
pub struct NewUrl {
    pub user_id: i64,
    pub domain_id: i64,
    pub slug: ValidSlug,
    pub target_url: ValidatedTargetUrl,
    pub title: Option<String>,
    pub notes: Option<String>,
    pub password_hash: Option<String>,
    pub expires_at: Option<String>,
    pub max_clicks: Option<i64>,
    pub redirect_type: RedirectType,
    pub redirect_mode: RedirectMode,
    pub splash_delay_seconds: SplashDelay,
    pub splash_title: Option<String>,
    pub splash_message: Option<String>,
    pub is_custom_slug: bool,
}

const SELECT: &str =
    "SELECT id, user_id, domain_id, slug, target_url, title, notes, password_hash, \
                      expires_at, max_clicks, click_count, unique_click_count, redirect_type, \
                      redirect_mode, splash_delay_seconds, splash_title, splash_message, \
                      status, admin_disabled_at, is_custom_slug, last_clicked_at, created_at, \
                      updated_at, deleted_at \
                      FROM urls";

/// Insert a short link.
pub async fn create(pool: &Pool, new_url: &NewUrl) -> Result<i64, sqlx::Error> {
    let now = time::now_iso();
    let id = sqlx::query_scalar::<_, i64>(
        "INSERT INTO urls (user_id, domain_id, slug, target_url, title, notes, password_hash,
                           expires_at, max_clicks, redirect_type, redirect_mode,
                           splash_delay_seconds, splash_title, splash_message, status,
                           is_custom_slug, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, 'active', $15, $16, $17) RETURNING id",
    )
    .bind(new_url.user_id)
    .bind(new_url.domain_id)
    .bind(new_url.slug.as_str())
    .bind(new_url.target_url.as_str())
    .bind(new_url.title.as_deref())
    .bind(new_url.notes.as_deref())
    .bind(new_url.password_hash.as_deref())
    .bind(new_url.expires_at.as_deref())
    .bind(new_url.max_clicks)
    .bind(new_url.redirect_type.code())
    .bind(new_url.redirect_mode.as_str())
    .bind(new_url.splash_delay_seconds.seconds())
    .bind(new_url.splash_title.as_deref())
    .bind(new_url.splash_message.as_deref())
    .bind(i64::from(new_url.is_custom_slug))
    .bind(&now)
    .bind(&now)
    .fetch_one(pool)
    .await?;
    Ok(id)
}

/// Insert a short link only while the user is below `limit` live links.
///
/// The count and the insert run in one write transaction, so two concurrent
/// creations cannot both pass a check made before either insert. Returns `None` when the
/// quota is already full.
pub async fn create_within_quota(
    pool: &Pool,
    new_url: &NewUrl,
    limit: i64,
) -> Result<Option<i64>, sqlx::Error> {
    let now = time::now_iso();
    // 計數與插入同屬一個寫入交易：PostgreSQL 不會序列化 autocommit 敘述，
    // 單一 `INSERT … SELECT … WHERE (SELECT COUNT(*) …)` 在並行時可能超額（FR-DB-6）。
    let mut tx = crate::db::begin_write(pool).await?;
    let id = sqlx::query_scalar::<_, i64>(
        "INSERT INTO urls (user_id, domain_id, slug, target_url, title, notes, password_hash,
                           expires_at, max_clicks, redirect_type, redirect_mode,
                           splash_delay_seconds, splash_title, splash_message, status,
                           is_custom_slug, created_at, updated_at)
         SELECT $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, 'active', $15, $16, $17
          WHERE (SELECT COUNT(*) FROM urls
                  WHERE user_id = $18 AND deleted_at IS NULL) < $19 RETURNING id",
    )
    .bind(new_url.user_id)
    .bind(new_url.domain_id)
    .bind(new_url.slug.as_str())
    .bind(new_url.target_url.as_str())
    .bind(new_url.title.as_deref())
    .bind(new_url.notes.as_deref())
    .bind(new_url.password_hash.as_deref())
    .bind(new_url.expires_at.as_deref())
    .bind(new_url.max_clicks)
    .bind(new_url.redirect_type.code())
    .bind(new_url.redirect_mode.as_str())
    .bind(new_url.splash_delay_seconds.seconds())
    .bind(new_url.splash_title.as_deref())
    .bind(new_url.splash_message.as_deref())
    .bind(i64::from(new_url.is_custom_slug))
    .bind(&now)
    .bind(&now)
    .bind(new_url.user_id)
    .bind(limit)
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(id)
}

/// Find a live link by id (any owner). Soft deleted links are not returned.
pub async fn find_by_id(pool: &Pool, id: i64) -> Result<Option<Url>, sqlx::Error> {
    sqlx::query_as::<_, Url>(&format!("{SELECT} WHERE id = $1 AND deleted_at IS NULL"))
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// Find a live link by id, restricted to its owner.
pub async fn find_owned(pool: &Pool, id: i64, user_id: i64) -> Result<Option<Url>, sqlx::Error> {
    sqlx::query_as::<_, Url>(&format!(
        "{SELECT} WHERE id = $1 AND user_id = $2 AND deleted_at IS NULL"
    ))
    .bind(id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// Find a live link by `(domain_id, slug)`. `slug` is `COLLATE NOCASE`, so this
/// is case-insensitive and uses the `(domain_id, slug)` unique index.
pub async fn find_by_domain_slug(
    pool: &Pool,
    domain_id: i64,
    slug: &str,
) -> Result<Option<Url>, sqlx::Error> {
    // Stored slugs are printable ASCII. Anything else cannot match on SQLite,
    // but PostgreSQL's ICU `nocase` would match a full-width `ａｂｃ` to `abc`
    // and reject a NUL byte outright, so both answer "not found" here.
    if !slug.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Ok(None);
    }
    sqlx::query_as::<_, Url>(&format!(
        "{SELECT} WHERE domain_id = $1 AND slug = $2 AND deleted_at IS NULL"
    ))
    .bind(domain_id)
    .bind(slug)
    .fetch_optional(pool)
    .await
}

/// True when the slug is taken on `domain_id` (including by soft deleted links,
/// which keep their slug reserved so old links cannot be hijacked).
pub async fn slug_taken(pool: &Pool, domain_id: i64, slug: &str) -> Result<bool, sqlx::Error> {
    let count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM urls WHERE domain_id = $1 AND slug = $2")
            .bind(domain_id)
            .bind(slug)
            .fetch_one(pool)
            .await?;
    Ok(count > 0)
}

/// Like [`slug_taken`], but ignores one row (used when moving a link or
/// changing its slug).
pub async fn slug_taken_excluding(
    pool: &Pool,
    domain_id: i64,
    slug: &str,
    exclude_id: i64,
) -> Result<bool, sqlx::Error> {
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM urls WHERE domain_id = $1 AND slug = $2 AND id <> $3",
    )
    .bind(domain_id)
    .bind(slug)
    .bind(exclude_id)
    .fetch_one(pool)
    .await?;
    Ok(count > 0)
}

/// Field changes applied by an update.
#[derive(Debug, Clone, Default)]
pub struct UrlUpdate {
    pub domain_id: Option<i64>,
    pub slug: Option<ValidSlug>,
    pub target_url: Option<ValidatedTargetUrl>,
    pub title: Option<Option<String>>,
    pub notes: Option<Option<String>>,
    pub password_hash: Option<Option<String>>,
    pub expires_at: Option<Option<String>>,
    pub max_clicks: Option<Option<i64>>,
    pub redirect_type: Option<RedirectType>,
    pub redirect_mode: Option<RedirectMode>,
    pub splash_delay_seconds: Option<SplashDelay>,
    pub splash_title: Option<Option<String>>,
    pub splash_message: Option<Option<String>>,
    pub status: Option<LinkStatus>,
    /// Administrator lock: `Some(Some(at))` sets it, `Some(None)` clears it.
    pub admin_disabled_at: Option<Option<String>>,
    pub is_custom_slug: Option<bool>,
}

impl UrlUpdate {
    pub fn is_empty(&self) -> bool {
        self.domain_id.is_none()
            && self.slug.is_none()
            && self.target_url.is_none()
            && self.title.is_none()
            && self.notes.is_none()
            && self.password_hash.is_none()
            && self.expires_at.is_none()
            && self.max_clicks.is_none()
            && self.redirect_type.is_none()
            && self.redirect_mode.is_none()
            && self.splash_delay_seconds.is_none()
            && self.splash_title.is_none()
            && self.splash_message.is_none()
            && self.status.is_none()
            && self.admin_disabled_at.is_none()
            && self.is_custom_slug.is_none()
    }
}

/// Apply a partial update. Returns the number of rows changed.
///
/// With `user_id` (the owner's path), setting `status = 'active'` only matches
/// links no administrator holds disabled.
pub async fn update(
    pool: &Pool,
    id: i64,
    user_id: Option<i64>,
    changes: &UrlUpdate,
) -> Result<u64, sqlx::Error> {
    let mut sql = String::from("UPDATE urls SET updated_at = $1");
    let mut binds: Vec<Bind> = vec![Bind::Text(time::now_iso())];
    // 每個欄位依加入順序取得下一個 `$N`，SQL 與綁定順序因此一致。
    macro_rules! set {
        ($column:ident, $bind:expr) => {{
            binds.push($bind);
            sql.push_str(&format!(
                concat!(", ", stringify!($column), " = ${}"),
                binds.len()
            ));
        }};
    }

    if let Some(value) = changes.domain_id {
        set!(domain_id, Bind::Int(value));
    }
    if let Some(value) = &changes.slug {
        set!(slug, Bind::Text(value.as_str().to_string()));
    }
    if let Some(value) = &changes.target_url {
        set!(target_url, Bind::Text(value.as_str().to_string()));
    }
    if let Some(value) = &changes.title {
        set!(title, Bind::OptText(value.clone()));
    }
    if let Some(value) = &changes.notes {
        set!(notes, Bind::OptText(value.clone()));
    }
    if let Some(value) = &changes.password_hash {
        set!(password_hash, Bind::OptText(value.clone()));
    }
    if let Some(value) = &changes.expires_at {
        set!(expires_at, Bind::OptText(value.clone()));
    }
    if let Some(value) = &changes.max_clicks {
        set!(max_clicks, Bind::OptInt(*value));
    }
    if let Some(value) = changes.redirect_type {
        set!(redirect_type, Bind::Int(value.code()));
    }
    if let Some(value) = changes.redirect_mode {
        set!(redirect_mode, Bind::Text(value.as_str().to_string()));
    }
    if let Some(value) = changes.splash_delay_seconds {
        set!(splash_delay_seconds, Bind::Int(value.seconds()));
    }
    if let Some(value) = &changes.splash_title {
        set!(splash_title, Bind::OptText(value.clone()));
    }
    if let Some(value) = &changes.splash_message {
        set!(splash_message, Bind::OptText(value.clone()));
    }
    if let Some(value) = changes.status {
        set!(status, Bind::Text(value.as_str().to_string()));
    }
    if let Some(value) = &changes.admin_disabled_at {
        set!(admin_disabled_at, Bind::OptText(value.clone()));
    }
    if let Some(value) = changes.is_custom_slug {
        set!(is_custom_slug, Bind::Int(i64::from(value)));
    }

    binds.push(Bind::Int(id));
    sql.push_str(&format!(" WHERE id = ${}", binds.len()));
    if let Some(user_id) = user_id {
        binds.push(Bind::Int(user_id));
        sql.push_str(&format!(" AND user_id = ${}", binds.len()));
    }
    sql.push_str(" AND deleted_at IS NULL");
    // 擁有者路徑（有 user_id）不得讓被管理員鎖定的連結恢復啟用；
    // 條件寫在 UPDATE 內，才不會與管理員的停用操作競爭。
    if user_id.is_some() && changes.status == Some(LinkStatus::Active) {
        sql.push_str(" AND admin_disabled_at IS NULL");
    }

    // Build the query with the final SQL text, then bind in placeholder order.
    let mut query = sqlx::query(&sql);
    for bind in &binds {
        query = match bind {
            Bind::Text(value) => query.bind(value),
            Bind::OptText(value) => query.bind(value),
            Bind::Int(value) => query.bind(value),
            Bind::OptInt(value) => query.bind(value),
        };
    }

    let result = query.execute(pool).await?;
    Ok(result.rows_affected())
}

enum Bind {
    Text(String),
    OptText(Option<String>),
    Int(i64),
    OptInt(Option<i64>),
}

/// Soft delete a link. The slug stays reserved.
///
/// A write transaction, so it cannot interleave with `url_previews::save`: on
/// PostgreSQL the trigger that removes the preview would not see a preview
/// that a concurrent first save has not committed yet, and the row would
/// outlive its link (FR-DB-6).
pub async fn soft_delete(pool: &Pool, id: i64, user_id: Option<i64>) -> Result<bool, sqlx::Error> {
    let now = time::now_iso();
    let mut tx = crate::db::begin_write(pool).await?;
    let result = match user_id {
        Some(user_id) => {
            sqlx::query(
                "UPDATE urls SET deleted_at = $1, updated_at = $2
                 WHERE id = $3 AND user_id = $4 AND deleted_at IS NULL",
            )
            .bind(&now)
            .bind(&now)
            .bind(id)
            .bind(user_id)
            .execute(&mut *tx)
            .await?
        }
        None => sqlx::query(
            "UPDATE urls SET deleted_at = $1, updated_at = $2 WHERE id = $3 AND deleted_at IS NULL",
        )
        .bind(&now)
        .bind(&now)
        .bind(id)
        .execute(&mut *tx)
        .await?,
    };
    tx.commit().await?;
    Ok(result.rows_affected() > 0)
}

/// Number of live links owned by a user.
pub async fn count_for_user(pool: &Pool, user_id: i64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("SELECT COUNT(*) FROM urls WHERE user_id = $1 AND deleted_at IS NULL")
        .bind(user_id)
        .fetch_one(pool)
        .await
}

/// Live links holding one slug, across every domain and owner.
///
/// The reference page owns `/docs`, so a link created before that release can
/// no longer be reached through the catch-all route. Startup reports how many
/// rows are affected instead of renaming or deleting them: the slug column is
/// `COLLATE NOCASE`, so a differently cased slug is reported too, and the owner
/// decides what to do with their own link.
pub async fn count_live_with_slug(pool: &Pool, slug: &str) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("SELECT COUNT(*) FROM urls WHERE slug = $1 AND deleted_at IS NULL")
        .bind(slug)
        .fetch_one(pool)
        .await
}

/// Live link counts behind the dashboard cards.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, FromRow)]
pub struct StateCounts {
    pub links: i64,
    pub active: i64,
    pub expired: i64,
}

/// Live links of a user: every link, those that currently redirect
/// ([`UrlState::Active`]) and the enabled ones past their expiry or click limit
/// ([`UrlState::Expired`], [`UrlState::LimitReached`]). A disabled link is
/// neither active nor expired, as [`Url::state_at`] reports it.
///
/// One statement, so a redirect that reaches a click limit meanwhile cannot be
/// counted in both cards.
pub async fn count_states_for_user(
    pool: &Pool,
    user_id: i64,
    now: &str,
) -> Result<StateCounts, sqlx::Error> {
    sqlx::query_as(
        "SELECT COUNT(*) AS links,
                CAST(COALESCE(SUM(CASE WHEN status = 'active'
                    AND (expires_at IS NULL OR expires_at > $1)
                    AND (max_clicks IS NULL OR click_count < max_clicks)
                    THEN 1 ELSE 0 END), 0) AS BIGINT) AS active,
                CAST(COALESCE(SUM(CASE WHEN status = 'active'
                    AND ((expires_at IS NOT NULL AND expires_at <= $1)
                         OR (max_clicks IS NOT NULL AND click_count >= max_clicks))
                    THEN 1 ELSE 0 END), 0) AS BIGINT) AS expired
         FROM urls
         WHERE user_id = $2 AND deleted_at IS NULL",
    )
    .bind(now)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// Sort orders accepted by the listing endpoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UrlSort {
    #[default]
    CreatedDesc,
    ClicksDesc,
    SlugAsc,
    UpdatedDesc,
    ExpiresAsc,
}

impl UrlSort {
    pub fn parse(value: Option<&str>) -> Self {
        match value.map(str::trim) {
            Some("clicks") | Some("clicks_desc") => Self::ClicksDesc,
            Some("slug") | Some("slug_asc") => Self::SlugAsc,
            Some("updated") | Some("updated_desc") => Self::UpdatedDesc,
            Some("expires") | Some("expires_asc") => Self::ExpiresAsc,
            _ => Self::CreatedDesc,
        }
    }

    fn as_int(self) -> i64 {
        match self {
            Self::CreatedDesc => 0,
            Self::ClicksDesc => 1,
            Self::SlugAsc => 2,
            Self::UpdatedDesc => 3,
            Self::ExpiresAsc => 4,
        }
    }
}

/// Filters for the owner facing listing.
#[derive(Debug, Clone, Default)]
pub struct UserUrlFilter {
    pub search: Option<String>,
    pub status: Option<String>,
    pub tag: Option<String>,
    pub sort: UrlSort,
}

/// Filters for the administrative listing.
#[derive(Debug, Clone, Default)]
pub struct AdminUrlFilter {
    pub search: Option<String>,
    pub status: Option<String>,
    pub user_id: Option<i64>,
    pub sort: UrlSort,
}

/// Escape LIKE wildcards so a search for `50%` is literal.
pub fn like_pattern(term: &str) -> String {
    let escaped = term
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    format!("%{escaped}%")
}

/// List links owned by one user.
pub async fn list_for_user(
    pool: &Pool,
    user_id: i64,
    filter: &UserUrlFilter,
    limit: i64,
    offset: i64,
) -> Result<Vec<Url>, sqlx::Error> {
    let search_sql = search_clause(crate::db::Dialect::of(pool));
    let search = filter.search.as_deref().map(like_pattern);
    let status = filter.status.as_deref();
    let tag = filter.tag.as_deref();

    sqlx::query_as::<_, Url>(&format!(
        "{SELECT}
         WHERE deleted_at IS NULL AND user_id = $1
           AND ($2 IS NULL OR status = $2)
           AND {search_sql}
           AND ($4 IS NULL OR id IN (SELECT ut.url_id FROM url_tags ut
                                     JOIN tags t ON t.id = ut.tag_id
                                     WHERE t.user_id = $1 AND t.name = $4))
         ORDER BY
           CASE WHEN $5 = 1 THEN click_count END DESC,
           CASE WHEN $5 = 2 THEN slug END ASC,
           CASE WHEN $5 = 3 THEN updated_at END DESC,
           CASE WHEN $5 = 4 THEN expires_at IS NULL END ASC,
           CASE WHEN $5 = 4 THEN expires_at END ASC,
           created_at DESC, id DESC
         LIMIT $6 OFFSET $7"
    ))
    .bind(user_id)
    .bind(status)
    .bind(search.as_deref())
    .bind(tag)
    .bind(filter.sort.as_int())
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await
}

/// Fetch a batch of live links owned by one user, ordered by `id ASC` for
/// keyset pagination.
pub async fn list_for_user_after_id(
    pool: &Pool,
    user_id: i64,
    after_id: i64,
    limit: i64,
) -> Result<Vec<Url>, sqlx::Error> {
    sqlx::query_as::<_, Url>(&format!(
        "{SELECT}
         WHERE user_id = $1 AND deleted_at IS NULL AND id > $2
         ORDER BY id ASC
         LIMIT $3"
    ))
    .bind(user_id)
    .bind(after_id)
    .bind(limit)
    .fetch_all(pool)
    .await
}

/// Count links owned by one user.
pub async fn count_for_user_filtered(
    pool: &Pool,
    user_id: i64,
    filter: &UserUrlFilter,
) -> Result<i64, sqlx::Error> {
    let search_sql = search_clause(crate::db::Dialect::of(pool));
    let search = filter.search.as_deref().map(like_pattern);
    sqlx::query_scalar(&format!(
        "SELECT COUNT(*) FROM urls
         WHERE deleted_at IS NULL AND user_id = $1
           AND ($2 IS NULL OR status = $2)
           AND {search_sql}
           AND ($4 IS NULL OR id IN (SELECT ut.url_id FROM url_tags ut
                                     JOIN tags t ON t.id = ut.tag_id
                                     WHERE t.user_id = $1 AND t.name = $4))"
    ))
    .bind(user_id)
    .bind(filter.status.as_deref())
    .bind(search.as_deref())
    .bind(filter.tag.as_deref())
    .fetch_one(pool)
    .await
}

/// List every link (administrative view).
pub async fn list_all(
    pool: &Pool,
    filter: &AdminUrlFilter,
    limit: i64,
    offset: i64,
) -> Result<Vec<Url>, sqlx::Error> {
    let search_sql = search_clause(crate::db::Dialect::of(pool));
    let search = filter.search.as_deref().map(like_pattern);
    sqlx::query_as::<_, Url>(&format!(
        "{SELECT}
         WHERE deleted_at IS NULL
           AND ($1 IS NULL OR user_id = $1)
           AND ($2 IS NULL OR status = $2)
           AND {search_sql}
         ORDER BY
           CASE WHEN $4 = 1 THEN click_count END DESC,
           CASE WHEN $4 = 2 THEN slug END ASC,
           created_at DESC, id DESC
         LIMIT $5 OFFSET $6"
    ))
    .bind(filter.user_id)
    .bind(filter.status.as_deref())
    .bind(search.as_deref())
    .bind(filter.sort.as_int())
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await
}

/// Count every link (administrative view).
pub async fn count_all(pool: &Pool, filter: &AdminUrlFilter) -> Result<i64, sqlx::Error> {
    let search_sql = search_clause(crate::db::Dialect::of(pool));
    let search = filter.search.as_deref().map(like_pattern);
    sqlx::query_scalar(&format!(
        "SELECT COUNT(*) FROM urls
         WHERE deleted_at IS NULL
           AND ($1 IS NULL OR user_id = $1)
           AND ($2 IS NULL OR status = $2)
           AND {search_sql}"
    ))
    .bind(filter.user_id)
    .bind(filter.status.as_deref())
    .bind(search.as_deref())
    .fetch_one(pool)
    .await
}

/// Global link statistics (administrative dashboard).
pub async fn global_counts(pool: &Pool) -> Result<(i64, i64, i64), sqlx::Error> {
    let row: (i64, i64, i64) = sqlx::query_as(
        "SELECT COUNT(*), CAST(COALESCE(SUM(click_count), 0) AS BIGINT),
                CAST(COALESCE(SUM(CASE WHEN expires_at IS NOT NULL AND expires_at <= $1 THEN 1 ELSE 0 END), 0) AS BIGINT)
         FROM urls WHERE deleted_at IS NULL",
    )
    .bind(time::now_iso())
    .fetch_one(pool)
    .await?;
    Ok(row)
}

/// Global link counts for `/metrics`: `(total, active)` among non-deleted links.
pub async fn metrics_counts(pool: &Pool) -> Result<(i64, i64), sqlx::Error> {
    sqlx::query_as(
        "SELECT COUNT(*),
                CAST(COALESCE(SUM(CASE WHEN status = 'active'
                    AND (expires_at IS NULL OR expires_at > $1)
                    AND (max_clicks IS NULL OR click_count < max_clicks)
                    THEN 1 ELSE 0 END), 0) AS BIGINT)
         FROM urls WHERE deleted_at IS NULL",
    )
    .bind(time::now_iso())
    .fetch_one(pool)
    .await
}

/// `$3`, the escaped search pattern, matched ASCII-case-insensitively against
/// slug, destination and title on either backend (SPEC §6.6).
fn search_clause(dialect: crate::db::Dialect) -> String {
    format!(
        "($3 IS NULL OR {} OR {} OR {})",
        dialect.ci_like("slug", "$3"),
        dialect.ci_like("target_url", "$3"),
        dialect.ci_like("COALESCE(title, '')", "$3"),
    )
}
