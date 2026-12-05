use super::*;
use crate::data::repositories::anonymous_activity;
use futures_util::FutureExt;
use sqlx::Executor;
use std::panic::AssertUnwindSafe;

#[tokio::test]
async fn snapshot_preparation_seals_open_activity_using_source_evidence() {
    let path = std::path::Path::new(":memory:");
    let source = sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap();
    crate::data::sqlite_pool::prepare_pool_schema(&source, path)
        .await
        .unwrap();
    source.execute("INSERT INTO sessions(id,app_name,exe_name,start_time) VALUES(1,'Editor','editor.exe',1000);
        INSERT INTO session_title_samples(session_id,title,start_time) VALUES(1,'Page',1000);
        INSERT INTO settings(key,value) VALUES('__tracker_last_successful_sample_ms','8000');").await.unwrap();
    restore::prepare_snapshot_restore(&source, 10000)
        .await
        .unwrap();
    let native: (i64, i64) = sqlx::query_as("SELECT end_time,duration FROM sessions")
        .fetch_one(&source)
        .await
        .unwrap();
    assert_eq!(native, (8000, 7000));
    let title_end: i64 = sqlx::query_scalar("SELECT end_time FROM session_title_samples")
        .fetch_one(&source)
        .await
        .unwrap();
    assert_eq!(title_end, 8000);
    source.close().await;
}

#[tokio::test]
async fn snapshot_merge_preserves_all_record_domains_and_rolls_back_late_failure() {
    let dir = tests::SnapshotTestDirectory::new("snapshot-merge");
    let source_path = dir.0.join("source.db");
    let source = crate::data::sqlite_pool::open_single_connection_sqlite_pool(&source_path, true)
        .await
        .unwrap();
    crate::data::sqlite_pool::prepare_pool_schema(&source, &source_path)
        .await
        .unwrap();
    let target_path = dir.0.join("target.db");
    let target = crate::data::sqlite_pool::open_single_connection_sqlite_pool(&target_path, true)
        .await
        .unwrap();
    crate::data::sqlite_pool::prepare_pool_schema(&target, &target_path)
        .await
        .unwrap();
    let outcome = AssertUnwindSafe(async {
    source.execute("INSERT INTO sessions(id,app_name,exe_name,start_time,end_time,duration) VALUES(1,'Source','source.exe',1000,2000,1000);
        INSERT INTO session_title_samples(session_id,title,start_time,end_time) VALUES(1,'Source title',1000,2000);
        INSERT INTO settings(key,value) VALUES('idle_timeout_secs','900');
        INSERT INTO icon_cache(exe_name,icon_base64,last_updated) VALUES('source.exe','icon',1);").await.unwrap();
    anonymous_activity::observe(&source, 30)
        .await
        .unwrap();
    anonymous_activity::seal(&source, 60).await.unwrap();
    let anonymous = anonymous_activity::read_range(&source, 0, 100)
        .await
        .unwrap();
    let archive = dir.0.join("snapshot.zip");
    write_snapshot_archive(&source, &archive, "test")
        .await
        .unwrap();
    source.close().await;
    target.execute("INSERT INTO sessions(id,app_name,exe_name,start_time,end_time,duration) VALUES(1,'Target','target.exe',10,20,10);
        INSERT INTO settings(key,value) VALUES('idle_timeout_secs','300');
        CREATE TRIGGER reject_anonymous BEFORE INSERT ON anonymous_activity BEGIN SELECT RAISE(ABORT,'late merge failure'); END;").await.unwrap();
    let prepared = prepare_snapshot_backup(&archive)
        .await
        .unwrap();
    let candidate = open_snapshot_pool(&prepared.db_path, false).await.unwrap();
    assert!(restore::merge_snapshot_backup(candidate, &target)
        .await
        .unwrap_err()
        .contains("late merge failure"));
    for table in [
        "session_title_samples",
    ] {
        assert_eq!(
            count_table(&target, table).await.unwrap(),
            0,
            "{table} must roll back"
        );
    }
    assert_eq!(count_table(&target, "sessions").await.unwrap(), 1);
    target
        .execute("DROP TRIGGER reject_anonymous")
        .await
        .unwrap();
    for _ in 0..2 {
        let candidate = open_snapshot_pool(&prepared.db_path, false).await.unwrap();
        restore::merge_snapshot_backup(candidate, &target)
            .await
            .unwrap();
    }
    assert_eq!(count_table(&target, "sessions").await.unwrap(), 2);
    for table in [
        "session_title_samples",
    ] {
        assert_eq!(count_table(&target, table).await.unwrap(), 1, "{table}");
    }
    let title_owner: String = sqlx::query_scalar(
        "SELECT exe_name FROM sessions JOIN session_title_samples s ON sessions.id=s.session_id",
    )
    .fetch_one(&target)
    .await
    .unwrap();
    assert_eq!(title_owner, "source.exe");
    let idle_timeout: String = sqlx::query_scalar("SELECT value FROM settings WHERE key='idle_timeout_secs'")
        .fetch_one(&target)
        .await
        .unwrap();
    assert_eq!(idle_timeout, "300");
    assert_eq!(
        anonymous_activity::read_range(&target, 0, 100)
            .await
            .unwrap(),
        anonymous
    );
    }).catch_unwind().await;
    source.close().await;
    target.close().await;
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }
}
