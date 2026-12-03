//! `tags` and `url_tags` tables.

use crate::db::Pool;
use std::collections::HashMap;

use sqlx::{query_as, FromRow};

use crate::services::time::now_iso;

#[derive(Debug, Clone, FromRow)]
pub struct Tag {
    pub id: i64,
    pub user_id: i64,
    pub name: String,
    pub color: Option<String>,
    pub created_at: String,
}

/// Tag with the number of live links carrying it.
#[derive(Debug, Clone, FromRow)]
pub struct TagWithCount {
    pub id: i64,
    pub name: String,
    pub color: Option<String>,
    pub url_count: i64,
}

const SELECT: &str = "SELECT id, user_id, name, color, created_at FROM tags";

/// Create the tag when missing, then return its id.
pub async fn ensure(pool: &Pool, user_id: i64, name: &str) -> Result<i64, sqlx::Error> {
    sqlx::query(
        "INSERT INTO tags (user_id, name, created_at) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
    )
    .bind(user_id)
    .bind(name)
    .bind(now_iso())
    .execute(pool)
    .await?;

    sqlx::query_scalar("SELECT id FROM tags WHERE user_id = $1 AND name = $2")
        .bind(user_id)
        .bind(name)
        .fetch_one(pool)
        .await
}

/// Find one tag by name.
pub async fn find_by_name(
    pool: &Pool,
    user_id: i64,
    name: &str,
) -> Result<Option<Tag>, sqlx::Error> {
    sqlx::query_as::<_, Tag>(&format!("{SELECT} WHERE user_id = $1 AND name = $2"))
        .bind(user_id)
        .bind(name)
        .fetch_optional(pool)
        .await
}

/// Tags of one user, with usage counts.
pub async fn list_for_user(pool: &Pool, user_id: i64) -> Result<Vec<TagWithCount>, sqlx::Error> {
    sqlx::query_as::<_, TagWithCount>(
        "SELECT t.id, t.name, t.color,
                (SELECT COUNT(*) FROM url_tags ut JOIN urls u ON u.id = ut.url_id
                 WHERE ut.tag_id = t.id AND u.deleted_at IS NULL) AS url_count
         FROM tags t
         WHERE t.user_id = $1
         ORDER BY t.name COLLATE NOCASE ASC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// Tags attached to a link.
pub async fn for_url(pool: &Pool, url_id: i64) -> Result<Vec<Tag>, sqlx::Error> {
    sqlx::query_as::<_, Tag>(&format!(
        "{SELECT} WHERE id IN (SELECT tag_id FROM url_tags WHERE url_id = $1)
         ORDER BY name COLLATE NOCASE ASC"
    ))
    .bind(url_id)
    .fetch_all(pool)
    .await
}

/// Tags for many links at once, keyed by link id.
pub async fn for_urls(pool: &Pool, url_ids: &[i64]) -> Result<HashMap<i64, Vec<Tag>>, sqlx::Error> {
    if url_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let placeholders = (1..=url_ids.len())
        .map(|index| format!("${index}"))
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "SELECT ut.url_id AS url_id, t.id, t.user_id, t.name, t.color, t.created_at
         FROM url_tags ut JOIN tags t ON t.id = ut.tag_id
         WHERE ut.url_id IN ({placeholders})
         ORDER BY t.name COLLATE NOCASE ASC"
    );
    #[derive(FromRow)]
    struct Row {
        url_id: i64,
        id: i64,
        user_id: i64,
        name: String,
        color: Option<String>,
        created_at: String,
    }

    let mut query = query_as::<_, Row>(&sql);
    for id in url_ids {
        query = query.bind(id);
    }
    let rows: Vec<Row> = query.fetch_all(pool).await?;
    let mut map: HashMap<i64, Vec<Tag>> = HashMap::new();
    for row in rows {
        map.entry(row.url_id).or_default().push(Tag {
            id: row.id,
            user_id: row.user_id,
            name: row.name,
            color: row.color,
            created_at: row.created_at,
        });
    }
    Ok(map)
}

/// Replace the tag set of a link.
pub async fn set_for_url(pool: &Pool, url_id: i64, tag_ids: &[i64]) -> Result<(), sqlx::Error> {
    let mut tx = crate::db::begin_write(pool).await?;
    sqlx::query("DELETE FROM url_tags WHERE url_id = $1")
        .bind(url_id)
        .execute(&mut *tx)
        .await?;
    for tag_id in tag_ids {
        sqlx::query("INSERT INTO url_tags (url_id, tag_id) VALUES ($1, $2) ON CONFLICT DO NOTHING")
            .bind(url_id)
            .bind(tag_id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Attach `tag_name` to `url_id` only if the link belongs to `user_id`, is live,
/// does not already carry the tag, and currently has fewer than `max_tags` tags.
/// Everything runs in one write transaction so concurrent requests cannot exceed
/// `max_tags` on either SQLite or PostgreSQL.
pub async fn add_to_url_under_cap(
    pool: &Pool,
    user_id: i64,
    url_id: i64,
    tag_name: &str,
    max_tags: i64,
) -> Result<bool, sqlx::Error> {
    let mut tx = crate::db::begin_write(pool).await?;

    let owned: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM urls WHERE id = $1 AND user_id = $2 AND deleted_at IS NULL",
    )
    .bind(url_id)
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await?;
    if owned.is_none() {
        tx.commit().await?;
        return Ok(false);
    }

    let current_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM url_tags WHERE url_id = $1")
        .bind(url_id)
        .fetch_one(&mut *tx)
        .await?;
    if current_count >= max_tags {
        tx.commit().await?;
        return Ok(false);
    }

    let already_has: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM url_tags ut JOIN tags t ON t.id = ut.tag_id
         WHERE ut.url_id = $1 AND t.user_id = $2 AND t.name = $3",
    )
    .bind(url_id)
    .bind(user_id)
    .bind(tag_name)
    .fetch_one(&mut *tx)
    .await?;
    if already_has > 0 {
        tx.commit().await?;
        return Ok(false);
    }

    sqlx::query(
        "INSERT INTO tags (user_id, name, created_at) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
    )
    .bind(user_id)
    .bind(tag_name)
    .bind(now_iso())
    .execute(&mut *tx)
    .await?;

    let tag_id: i64 = sqlx::query_scalar("SELECT id FROM tags WHERE user_id = $1 AND name = $2")
        .bind(user_id)
        .bind(tag_name)
        .fetch_one(&mut *tx)
        .await?;

    let result =
        sqlx::query("INSERT INTO url_tags (url_id, tag_id) VALUES ($1, $2) ON CONFLICT DO NOTHING")
            .bind(url_id)
            .bind(tag_id)
            .execute(&mut *tx)
            .await?;

    tx.commit().await?;
    Ok(result.rows_affected() > 0)
}

/// Detach one tag from a link. Returns `true` when an association was removed.
pub async fn remove_from_url(pool: &Pool, url_id: i64, tag_id: i64) -> Result<bool, sqlx::Error> {
    let result = sqlx::query("DELETE FROM url_tags WHERE url_id = $1 AND tag_id = $2")
        .bind(url_id)
        .bind(tag_id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() > 0)
}

/// Delete a tag owned by a user (the link association cascades).
pub async fn delete(pool: &Pool, tag_id: i64, user_id: i64) -> Result<bool, sqlx::Error> {
    let result = sqlx::query("DELETE FROM tags WHERE id = $1 AND user_id = $2")
        .bind(tag_id)
        .bind(user_id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() > 0)
}

/// Rename a tag.
pub async fn rename(
    pool: &Pool,
    tag_id: i64,
    user_id: i64,
    name: &str,
) -> Result<bool, sqlx::Error> {
    let result = sqlx::query("UPDATE tags SET name = $1 WHERE id = $2 AND user_id = $3")
        .bind(name)
        .bind(tag_id)
        .bind(user_id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() > 0)
}
