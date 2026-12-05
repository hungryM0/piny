use crate::schema;
use sqlx::{Executor, Pool, Sqlite};
use std::path::Path;

pub mod bootstrap;
pub mod diagnostics;
pub mod maintenance;
pub use bootstrap::open_single_connection_sqlite_pool;
pub use maintenance::{checkpoint_sqlite_pool, QUERY_STATISTICS_OPTIMIZE_MASK};

pub async fn prepare_pool_schema(pool: &Pool<Sqlite>, db_path: &Path) -> Result<(), String> {
    prepare_schema(pool)
        .await
        .map_err(|error| format!("无法准备数据库 `{}`：{error}", db_path.display()))
}

async fn prepare_schema(pool: &Pool<Sqlite>) -> Result<(), String> {
    let mut tx = pool.begin().await.map_err(|error| error.to_string())?;
    let version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| error.to_string())?;
    if version == schema::SCHEMA_VERSION {
        validate_schema(&mut tx).await?;
    } else if version == 0 {
        let tables: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%'")
                .fetch_one(&mut *tx)
                .await
                .map_err(|error| error.to_string())?;
        if tables != 0 {
            promote_v29(&mut tx).await?;
        }
        for sql in [
            schema::CURRENT_BASELINE_SCHEMA_SQL,
            schema::SESSION_RANGE_INDEX_SCHEMA_SQL,
            schema::ACTIVITY_READ_MODELS_SCHEMA_SQL,
            schema::ANONYMOUS_ACTIVITY_SCHEMA_SQL,
        ] {
            tx.execute(sql).await.map_err(|error| error.to_string())?;
        }
        validate_schema(&mut tx).await?;
        tx.execute("PRAGMA user_version = 30")
            .await
            .map_err(|error| error.to_string())?;
    } else {
        return Err(format!("不支持的 SQLite 数据库版本 {version}"));
    }
    tx.commit().await.map_err(|error| error.to_string())
}

async fn promote_v29(tx: &mut sqlx::Transaction<'_, Sqlite>) -> Result<(), String> {
    const V29_CHECKSUM: [u8; 48] = [
        0x51, 0xdc, 0xc2, 0x24, 0xc0, 0xf6, 0xbb, 0x49, 0xa6, 0xc9, 0xb5, 0x5b, 0xce, 0x36, 0xb0,
        0xcd, 0x00, 0xc1, 0xdf, 0xc1, 0x68, 0x8b, 0x63, 0x83, 0xa7, 0xe4, 0x2b, 0x89, 0x14, 0xe7,
        0x56, 0x88, 0x1a, 0xcc, 0xa1, 0x97, 0xe4, 0xbe, 0x62, 0x06, 0xc8, 0x81, 0xba, 0xe9, 0xbe,
        0xc5, 0xe7, 0x5a,
    ];
    let head: Option<(i64, String, Vec<u8>, bool)> = sqlx::query_as(
        "SELECT version, description, checksum, success FROM _sqlx_migrations
         ORDER BY version DESC LIMIT 1",
    )
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| format!("不支持的旧数据库格式：{error}"))?;
    let known = head.is_some_and(|(version, description, checksum, success)| {
        version == 29
            && description == "retire_app_categories"
            && checksum == V29_CHECKSUM
            && success
    });
    if !known {
        return Err("不支持的旧数据库格式".into());
    }
    validate_facts(tx).await?;
    tx.execute(include_str!("sqlite_pool/promote_v29.sql"))
        .await
        .map_err(|error| error.to_string())?;
    Ok(())
}

async fn validate_facts(tx: &mut sqlx::Transaction<'_, Sqlite>) -> Result<(), String> {
    for query in [
        "SELECT id, app_name, exe_name, window_title, start_time, end_time, duration, continuity_group_start_time FROM sessions LIMIT 0",
        "SELECT id, session_id, title, start_time, end_time FROM session_title_samples LIMIT 0",
        "SELECT id, start_time, end_time, observed_until FROM anonymous_activity LIMIT 0",
        "SELECT key, value FROM settings LIMIT 0",
        "SELECT exe_name, icon_base64, last_updated FROM icon_cache LIMIT 0",
    ] {
        tx.execute(query).await.map_err(|error| error.to_string())?;
    }
    Ok(())
}

async fn validate_schema(tx: &mut sqlx::Transaction<'_, Sqlite>) -> Result<(), String> {
    validate_facts(tx).await?;
    for query in [
        "SELECT source_revision FROM read_model_revision LIMIT 0",
        "SELECT model_name, schema_version, algorithm_version, timezone_fingerprint, state FROM read_model_state LIMIT 0",
        "SELECT start_ms, end_ms, generation FROM activity_summary_dirty_ranges LIMIT 0",
        "SELECT app_key, generation FROM app_catalog_dirty_keys LIMIT 0",
        "SELECT app_key, raw_exe_name, display_app_name, last_seen_ms FROM recorded_app_catalog LIMIT 0",
        "SELECT bucket_start_ms, bucket_end_ms, app_key, source_id, effective_duration_ms FROM activity_hourly_effective LIMIT 0",
        "SELECT start_time FROM sessions INDEXED BY idx_sessions_single_active WHERE end_time IS NULL LIMIT 0",
    ] {
        tx.execute(query).await.map_err(|error| error.to_string())?;
    }
    let required_triggers: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_schema WHERE type = 'trigger' AND name IN (
            'trg_read_model_sessions_insert', 'trg_read_model_sessions_update',
            'trg_read_model_sessions_delete', 'trg_anonymous_read_model_insert',
            'trg_anonymous_read_model_update', 'trg_anonymous_read_model_delete'
        )",
    )
    .fetch_one(&mut **tx)
    .await
    .map_err(|error| error.to_string())?;
    if required_triggers != 6 {
        return Err("缺少活动记录触发器".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::SqlitePool;

    #[tokio::test]
    async fn v29_promotion_keeps_local_activity_and_rejects_older_profiles() {
        let path = Path::new(":memory:");
        let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
        pool.execute(schema::CURRENT_BASELINE_SCHEMA_SQL)
            .await
            .unwrap();
        pool.execute(
            "CREATE TABLE anonymous_activity (id TEXT NOT NULL PRIMARY KEY, start_time INTEGER NOT NULL,
                end_time INTEGER, observed_until INTEGER NOT NULL, is_web INTEGER NOT NULL);
             CREATE TABLE _sqlx_migrations (version INTEGER PRIMARY KEY, description TEXT NOT NULL,
                checksum BLOB NOT NULL, success BOOLEAN NOT NULL);
             CREATE TABLE import_batches (id TEXT PRIMARY KEY);
             INSERT INTO import_batches VALUES ('imported');
             INSERT INTO sessions (id, app_name, exe_name, start_time, end_time, duration)
                VALUES (1, 'Editor', 'editor.exe', 100, 200, 100);
             INSERT INTO session_title_samples (session_id, title, start_time, end_time)
                VALUES (1, 'Draft', 110, 190);
             INSERT INTO anonymous_activity VALUES ('desktop', 300, 500, 500, 0), ('web', 600, 700, 700, 1);
             INSERT INTO settings VALUES ('tracking_paused','1'), ('language','en-US');
             INSERT INTO _sqlx_migrations VALUES
                (28, 'retire_web_recording', x'00', 1);",
        ).await.unwrap();
        assert!(prepare_pool_schema(&pool, path).await.is_err());
        let rejected_version: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(rejected_version, 0);
        let imported: String = sqlx::query_scalar("SELECT id FROM import_batches")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(imported, "imported");

        pool.execute(
            "INSERT INTO _sqlx_migrations VALUES (29, 'retire_app_categories',
             x'51dcc224c0f6bb49a6c9b55bce36b0cd00c1dfc1688b6383a7e42b8914e756881acca197e4be6206c881bae9bec5e75a', 1)",
        ).await.unwrap();
        prepare_pool_schema(&pool, path).await.unwrap();
        prepare_pool_schema(&pool, path).await.unwrap();
        let facts: (i64, String, String, String) = sqlx::query_as(
            "SELECT (SELECT duration FROM sessions), (SELECT title FROM session_title_samples),
             (SELECT id FROM anonymous_activity), (SELECT value FROM settings WHERE key='tracking_paused')",
        ).fetch_one(&pool).await.unwrap();
        assert_eq!(facts, (100, "Draft".into(), "desktop".into(), "1".into()));
        let removed: i64 = sqlx::query_scalar(
            "SELECT (SELECT COUNT(*) FROM sqlite_schema WHERE name IN ('_sqlx_migrations','import_batches'))
                + (SELECT COUNT(*) FROM settings WHERE key='language')",
        ).fetch_one(&pool).await.unwrap();
        assert_eq!(removed, 0);
        let version: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(version, schema::SCHEMA_VERSION);
    }
}
