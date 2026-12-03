//! `clicks` and `url_daily_stats` tables.

use crate::db::Pool;
use sqlx::FromRow;

#[derive(Debug, Clone, FromRow)]
pub struct Click {
    pub id: i64,
    pub url_id: i64,
    pub clicked_at: String,
    pub ip_hash: Option<String>,
    pub visitor_hash: Option<String>,
    pub user_agent: Option<String>,
    pub referrer: Option<String>,
    pub referrer_host: Option<String>,
    pub country_code: Option<String>,
    pub device_type: Option<String>,
    pub browser: Option<String>,
    pub os: Option<String>,
    pub is_bot: i64,
    pub is_unique: i64,
    pub password_protected: i64,
}

/// A click about to be stored.
#[derive(Debug, Clone)]
pub struct NewClick {
    pub url_id: i64,
    pub clicked_at: String,
    pub ip_hash: Option<String>,
    pub visitor_hash: Option<String>,
    pub user_agent: Option<String>,
    pub referrer: Option<String>,
    pub referrer_host: Option<String>,
    pub device_type: String,
    pub browser: String,
    pub os: String,
    pub is_bot: bool,
    pub is_unique: bool,
    pub password_protected: bool,
}

/// Dimensions that can be grouped in the statistics endpoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dimension {
    Referrer,
    Device,
    Browser,
    Os,
}

impl Dimension {
    /// Column name. Never derived from user input, so no injection risk.
    pub fn column(self) -> &'static str {
        match self {
            Self::Referrer => "COALESCE(referrer_host, 'direct')",
            Self::Device => "COALESCE(device_type, 'Unknown')",
            Self::Browser => "COALESCE(browser, 'Other')",
            Self::Os => "COALESCE(os, 'Unknown')",
        }
    }
}

/// Daily rollup row.
#[derive(Debug, Clone, FromRow)]
pub struct DailyStat {
    pub day: String,
    pub clicks: i64,
    pub unique_clicks: i64,
    pub bot_clicks: i64,
}

/// Aggregate numbers for one link.
#[derive(Debug, Clone, Default, FromRow)]
pub struct ClickSummary {
    pub total_clicks: i64,
    pub unique_clicks: i64,
    pub bot_clicks: i64,
    pub first_click_at: Option<String>,
    pub last_click_at: Option<String>,
}

impl ClickSummary {
    pub fn human_clicks(&self) -> i64 {
        (self.total_clicks - self.bot_clicks).max(0)
    }
}

/// Label/count pair used by the breakdown charts.
#[derive(Debug, Clone, FromRow)]
pub struct DimensionCount {
    pub label: String,
    pub count: i64,
}

/// Has this visitor already clicked this link?
pub async fn visitor_seen(
    pool: &Pool,
    url_id: i64,
    visitor_hash: &str,
) -> Result<bool, sqlx::Error> {
    let found: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM clicks WHERE url_id = $1 AND visitor_hash = $2 LIMIT 1")
            .bind(url_id)
            .bind(visitor_hash)
            .fetch_optional(pool)
            .await?;
    Ok(found.is_some())
}

/// Insert one click row.
pub async fn insert(pool: &Pool, click: &NewClick) -> Result<i64, sqlx::Error> {
    let id = sqlx::query_scalar::<_, i64>(
        "INSERT INTO clicks (url_id, clicked_at, ip_hash, visitor_hash, user_agent, referrer,
                             referrer_host, device_type, browser, os, is_bot, is_unique,
                             password_protected)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13) RETURNING id",
    )
    .bind(click.url_id)
    .bind(&click.clicked_at)
    .bind(click.ip_hash.as_deref())
    .bind(click.visitor_hash.as_deref())
    .bind(click.user_agent.as_deref())
    .bind(click.referrer.as_deref())
    .bind(click.referrer_host.as_deref())
    .bind(&click.device_type)
    .bind(&click.browser)
    .bind(&click.os)
    .bind(i64::from(click.is_bot))
    .bind(i64::from(click.is_unique))
    .bind(i64::from(click.password_protected))
    .fetch_one(pool)
    .await?;
    Ok(id)
}

/// Upsert the daily rollup row for a click.
pub async fn bump_daily(
    pool: &Pool,
    url_id: i64,
    day: &str,
    is_unique: bool,
    is_bot: bool,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO url_daily_stats (url_id, day, clicks, unique_clicks, bot_clicks)
         VALUES ($1, $2, 1, $3, $4)
         ON CONFLICT (url_id, day) DO UPDATE SET
             clicks = url_daily_stats.clicks + 1,
             unique_clicks = url_daily_stats.unique_clicks + excluded.unique_clicks,
             bot_clicks = url_daily_stats.bot_clicks + excluded.bot_clicks",
    )
    .bind(url_id)
    .bind(day)
    .bind(i64::from(is_unique))
    .bind(i64::from(is_bot))
    .execute(pool)
    .await?;
    Ok(())
}

/// Update the denormalised counters on the link itself.
pub async fn bump_url_counters(
    pool: &Pool,
    url_id: i64,
    clicked_at: &str,
    is_unique: bool,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE urls SET click_count = click_count + 1,
                         unique_click_count = unique_click_count + $1,
                         last_clicked_at = $2
         WHERE id = $3",
    )
    .bind(i64::from(is_unique))
    .bind(clicked_at)
    .bind(url_id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Recent clicks of one link, newest first.
pub async fn recent_for_url(
    pool: &Pool,
    url_id: i64,
    limit: i64,
    offset: i64,
) -> Result<Vec<Click>, sqlx::Error> {
    sqlx::query_as::<_, Click>(
        "SELECT id, url_id, clicked_at, ip_hash, visitor_hash, user_agent, referrer, referrer_host,
                country_code, device_type, browser, os, is_bot, is_unique, password_protected
         FROM clicks WHERE url_id = $1
         ORDER BY clicked_at DESC, id DESC
         LIMIT $2 OFFSET $3",
    )
    .bind(url_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await
}

/// Fetch a batch of clicks for one link, ordered by `id ASC` for keyset pagination.
pub async fn list_for_url_after_id(
    pool: &Pool,
    url_id: i64,
    after_id: i64,
    limit: i64,
) -> Result<Vec<Click>, sqlx::Error> {
    sqlx::query_as::<_, Click>(
        "SELECT id, url_id, clicked_at, ip_hash, visitor_hash, user_agent, referrer, referrer_host,
                country_code, device_type, browser, os, is_bot, is_unique, password_protected
         FROM clicks
         WHERE url_id = $1 AND id > $2
         ORDER BY id ASC
         LIMIT $3",
    )
    .bind(url_id)
    .bind(after_id)
    .bind(limit)
    .fetch_all(pool)
    .await
}

/// Number of click rows for a link.
pub async fn count_for_url(pool: &Pool, url_id: i64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("SELECT COUNT(*) FROM clicks WHERE url_id = $1")
        .bind(url_id)
        .fetch_one(pool)
        .await
}

/// Aggregate summary for one link.
pub async fn summary_for_url(pool: &Pool, url_id: i64) -> Result<ClickSummary, sqlx::Error> {
    sqlx::query_as::<_, ClickSummary>(
        "SELECT COUNT(*) AS total_clicks,
                CAST(COALESCE(SUM(is_unique), 0) AS BIGINT) AS unique_clicks,
                CAST(COALESCE(SUM(is_bot), 0) AS BIGINT) AS bot_clicks,
                MIN(clicked_at) AS first_click_at,
                MAX(clicked_at) AS last_click_at
         FROM clicks WHERE url_id = $1",
    )
    .bind(url_id)
    .fetch_one(pool)
    .await
}

/// Daily series for one link, oldest first.
pub async fn daily_series(
    pool: &Pool,
    url_id: i64,
    from_day: &str,
) -> Result<Vec<DailyStat>, sqlx::Error> {
    sqlx::query_as::<_, DailyStat>(
        "SELECT day, clicks, unique_clicks, bot_clicks
         FROM url_daily_stats
         WHERE url_id = $1 AND day >= $2
         ORDER BY day ASC",
    )
    .bind(url_id)
    .bind(from_day)
    .fetch_all(pool)
    .await
}

/// Grouped counts for one dimension of a single link.
pub async fn breakdown_for_url(
    pool: &Pool,
    url_id: i64,
    dimension: Dimension,
    limit: i64,
) -> Result<Vec<DimensionCount>, sqlx::Error> {
    let sql = format!(
        "SELECT {} AS label, COUNT(*) AS count
         FROM clicks WHERE url_id = $1
         GROUP BY label ORDER BY count DESC, label ASC LIMIT $2",
        dimension.column()
    );
    sqlx::query_as::<_, DimensionCount>(&sql)
        .bind(url_id)
        .bind(limit)
        .fetch_all(pool)
        .await
}

/// Totals across every link of one user (dashboard cards).
pub async fn user_summary(pool: &Pool, user_id: i64) -> Result<ClickSummary, sqlx::Error> {
    sqlx::query_as::<_, ClickSummary>(
        "SELECT COUNT(*) AS total_clicks,
                CAST(COALESCE(SUM(c.is_unique), 0) AS BIGINT) AS unique_clicks,
                CAST(COALESCE(SUM(c.is_bot), 0) AS BIGINT) AS bot_clicks,
                MIN(c.clicked_at) AS first_click_at,
                MAX(c.clicked_at) AS last_click_at
         FROM clicks c JOIN urls u ON u.id = c.url_id
         WHERE u.user_id = $1 AND u.deleted_at IS NULL",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// Daily totals across every link of one user.
pub async fn user_daily_series(
    pool: &Pool,
    user_id: i64,
    from_day: &str,
) -> Result<Vec<DailyStat>, sqlx::Error> {
    sqlx::query_as::<_, DailyStat>(
        "SELECT s.day AS day,
                CAST(SUM(s.clicks) AS BIGINT) AS clicks,
                CAST(SUM(s.unique_clicks) AS BIGINT) AS unique_clicks,
                CAST(SUM(s.bot_clicks) AS BIGINT) AS bot_clicks
         FROM url_daily_stats s JOIN urls u ON u.id = s.url_id
         WHERE u.user_id = $1 AND u.deleted_at IS NULL AND s.day >= $2
         GROUP BY s.day
         ORDER BY s.day ASC",
    )
    .bind(user_id)
    .bind(from_day)
    .fetch_all(pool)
    .await
}

/// Clicks recorded since `from` for one user.
pub async fn user_clicks_since(pool: &Pool, user_id: i64, from: &str) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM clicks c JOIN urls u ON u.id = c.url_id
         WHERE u.user_id = $1 AND u.deleted_at IS NULL AND c.clicked_at >= $2",
    )
    .bind(user_id)
    .bind(from)
    .fetch_one(pool)
    .await
}

/// Best performing links of one user.
pub async fn top_urls_for_user(
    pool: &Pool,
    user_id: i64,
    limit: i64,
) -> Result<Vec<(i64, String, String, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, slug, target_url, click_count FROM urls
         WHERE user_id = $1 AND deleted_at IS NULL
         ORDER BY click_count DESC, created_at DESC LIMIT $2",
    )
    .bind(user_id)
    .bind(limit)
    .fetch_all(pool)
    .await
}

/// Retention: delete clicks older than `before`.
pub async fn delete_older_than(pool: &Pool, before: &str) -> Result<u64, sqlx::Error> {
    let result = sqlx::query("DELETE FROM clicks WHERE clicked_at < $1")
        .bind(before)
        .execute(pool)
        .await?;
    Ok(result.rows_affected())
}

/// Retention: drop rollup rows for days older than `before_day`.
pub async fn delete_daily_before(pool: &Pool, before_day: &str) -> Result<u64, sqlx::Error> {
    let result = sqlx::query("DELETE FROM url_daily_stats WHERE day < $1")
        .bind(before_day)
        .execute(pool)
        .await?;
    Ok(result.rows_affected())
}

/// Global click totals (administrative dashboard).
pub async fn global_totals(pool: &Pool) -> Result<(i64, i64, i64), sqlx::Error> {
    sqlx::query_as(
        "SELECT COUNT(*), CAST(COALESCE(SUM(is_unique), 0) AS BIGINT), CAST(COALESCE(SUM(is_bot), 0) AS BIGINT) FROM clicks",
    )
    .fetch_one(pool)
    .await
}
