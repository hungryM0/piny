use crate::domain::backup::{BackupWebActivitySegment, BackupWebFaviconCache};
use sqlx::{Pool, Row, Sqlite, Transaction};
use std::collections::HashMap;
pub(super) async fn seal_interrupted_segments(
    pool: &Pool<Sqlite>,
    now_ms: i64,
) -> Result<bool, sqlx::Error> {
    let result = sqlx::query("UPDATE web_activity_segments SET end_time = CASE WHEN updated_at BETWEEN start_time AND ? THEN updated_at ELSE start_time END, duration = CASE WHEN updated_at BETWEEN start_time AND ? THEN updated_at - start_time ELSE 0 END WHERE end_time IS NULL")
        .bind(now_ms).bind(now_ms).execute(pool).await?;
    Ok(result.rows_affected() > 0)
}

pub(super) async fn fetch_all_for_backup(
    pool: &Pool<Sqlite>,
) -> Result<Vec<BackupWebActivitySegment>, String> {
    let rows = sqlx::query(
        "SELECT id, (SELECT session_id FROM web_activity_native_sessions WHERE segment_id = web_activity_segments.id) AS native_session_id, browser_client_id, browser_kind, browser_exe_name, domain,
                normalized_domain, url, title, favicon_url, start_time, end_time,
                duration, source, created_at, updated_at
         FROM web_activity_segments
         ORDER BY id ASC",
    )
    .fetch_all(pool)
    .await
    .map_err(|error| format!("failed to read web activity for backup: {error}"))?;

    Ok(rows
        .into_iter()
        .map(|row| BackupWebActivitySegment {
            native_session_id: row.get("native_session_id"),

            browser_client_id: row.get("browser_client_id"),
            browser_kind: row.get("browser_kind"),
            browser_exe_name: row.get("browser_exe_name"),
            domain: row.get("domain"),
            normalized_domain: row.get("normalized_domain"),
            url: row.get("url"),
            title: row.get("title"),
            favicon_url: row.get("favicon_url"),
            start_time: row.get("start_time"),
            end_time: row.get("end_time"),
            duration: row.get("duration"),
            source: row.get("source"),
            created_at: row.get("created_at"),
            updated_at: row.get("updated_at"),
        })
        .collect())
}

pub(super) async fn fetch_all_favicon_cache_for_backup(
    pool: &Pool<Sqlite>,
) -> Result<Vec<BackupWebFaviconCache>, String> {
    let rows = sqlx::query(
        "SELECT normalized_domain, favicon_url, updated_at FROM web_favicon_cache ORDER BY normalized_domain ASC",
    )
    .fetch_all(pool)
    .await
    .map_err(|error| format!("failed to read web favicon cache for backup: {error}"))?;
    Ok(rows
        .into_iter()
        .map(|row| BackupWebFaviconCache {
            normalized_domain: row.get("normalized_domain"),
            favicon_url: row.get("favicon_url"),
            updated_at: row.get("updated_at"),
        })
        .collect())
}

pub(super) async fn insert_missing_favicon_cache_for_restore(
    tx: &mut Transaction<'_, Sqlite>,
    entries: &[BackupWebFaviconCache],
) -> Result<(), String> {
    for entry in entries {
        insert_missing_favicon_cache_tx(
            tx,
            &entry.normalized_domain,
            Some(&entry.favicon_url),
            entry.updated_at,
        )
        .await
        .map_err(|error| format!("failed to merge web favicon cache: {error}"))?;
    }
    Ok(())
}

pub(super) async fn insert_missing_for_restore(
    tx: &mut Transaction<'_, Sqlite>,
    segments: &[BackupWebActivitySegment],
    session_id_map: &HashMap<i64, i64>,
) -> Result<(), String> {
    for segment in segments {
        let inserted = sqlx::query(
            "INSERT INTO web_activity_segments (
                browser_client_id, browser_kind, browser_exe_name, domain,
                normalized_domain, url, title, favicon_url, start_time, end_time,
                duration, source, created_at, updated_at
             )
             SELECT ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?
             WHERE NOT EXISTS (
                SELECT 1
                FROM web_activity_segments
                WHERE browser_client_id = ?
                  AND browser_kind = ?
                  AND LOWER(browser_exe_name) = LOWER(?)
                  AND start_time = ?
             )
               AND (? IS NOT NULL OR NOT EXISTS (
                 SELECT 1 FROM web_activity_segments WHERE end_time IS NULL
               ))",
        )
        .bind(&segment.browser_client_id)
        .bind(&segment.browser_kind)
        .bind(&segment.browser_exe_name)
        .bind(&segment.domain)
        .bind(&segment.normalized_domain)
        .bind(&segment.url)
        .bind(&segment.title)
        .bind(&segment.favicon_url)
        .bind(segment.start_time)
        .bind(segment.end_time)
        .bind(segment.duration)
        .bind(&segment.source)
        .bind(segment.created_at)
        .bind(segment.updated_at)
        .bind(&segment.browser_client_id)
        .bind(&segment.browser_kind)
        .bind(&segment.browser_exe_name)
        .bind(segment.start_time)
        .bind(segment.end_time)
        .execute(&mut **tx)
        .await
        .map_err(|error| format!("failed to merge restore web activity: {error}"))?;
        if inserted.rows_affected() > 0 {
            bind_native_session_tx(
                tx,
                inserted.last_insert_rowid(),
                segment
                    .native_session_id
                    .and_then(|id| session_id_map.get(&id).copied()),
            )
            .await
            .map_err(|error| format!("failed to restore native web relation: {error}"))?;
        }
        insert_missing_favicon_cache_tx(
            tx,
            &segment.normalized_domain,
            segment.favicon_url.as_deref(),
            segment.updated_at,
        )
        .await
        .map_err(|error| format!("failed to merge restore web favicon cache: {error}"))?;
    }

    Ok(())
}

async fn bind_native_session_tx(
    tx: &mut Transaction<'_, Sqlite>,
    segment_id: i64,
    session_id: Option<i64>,
) -> Result<(), sqlx::Error> {
    if let Some(session_id) = session_id {
        sqlx::query(
            "INSERT INTO web_activity_native_sessions (segment_id, session_id) VALUES (?, ?)",
        )
        .bind(segment_id)
        .bind(session_id)
        .execute(&mut **tx)
        .await?;
        // Merge may retain a shorter, already closed native session. Binding a
        // new child must enforce that existing boundary without updating its parent.
        let boundary: Option<(i64, i64)> = sqlx::query_as(
            "SELECT w.start_time, MIN(COALESCE(w.end_time, w.updated_at + ?), s.end_time)
             FROM web_activity_segments w JOIN sessions s ON s.id = ?
             WHERE w.id = ? AND s.end_time IS NOT NULL
               AND (w.end_time IS NULL OR w.end_time > MAX(w.start_time, s.end_time))",
        )
        .bind(45_000_i64)
        .bind(session_id)
        .bind(segment_id)
        .fetch_optional(&mut **tx)
        .await?;
        if let Some((start, end)) = boundary {
            finish_segment_tx(tx, segment_id, start, end).await?;
        }
    }
    Ok(())
}

async fn finish_segment_tx(
    tx: &mut Transaction<'_, Sqlite>,
    id: i64,
    start_time: i64,
    raw_end_time: i64,
) -> Result<(), sqlx::Error> {
    let end_time = raw_end_time.max(start_time);
    let duration = end_time - start_time;
    sqlx::query(
        "UPDATE web_activity_segments
         SET end_time = ?,
             duration = ?,
             updated_at = ?
         WHERE id = ?",
    )
    .bind(end_time)
    .bind(duration)
    .bind(end_time)
    .bind(id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn insert_missing_favicon_cache_tx(
    tx: &mut Transaction<'_, Sqlite>,
    normalized_domain: &str,
    favicon_url: Option<&str>,
    timestamp_ms: i64,
) -> Result<(), sqlx::Error> {
    let domain = normalized_domain.trim();
    let favicon = favicon_url.unwrap_or("").trim();
    if domain.is_empty() || favicon.is_empty() {
        return Ok(());
    }

    sqlx::query(
        "INSERT OR IGNORE INTO web_favicon_cache (normalized_domain, favicon_url, updated_at)
         VALUES (?, ?, ?)",
    )
    .bind(domain)
    .bind(favicon)
    .bind(timestamp_ms)
    .execute(&mut **tx)
    .await?;

    Ok(())
}
