use super::*;
use patina_activity::{ExportDataRequest, StorageRequest as R};
use patina_activity_model::views::storage::StorageReply;
use serde_json::json;

macro_rules! response {
    ($value:expr, $kind:ident) => {
        match $value {
            StorageReply::$kind(value) => value,
            _ => panic!("Expected {}", stringify!($kind)),
        }
    };
}

#[tokio::test]
async fn exports_preserve_source_values_and_format_specific_cells() -> Result<(), Error> {
    use arrow::array::{Array, Float64Array, Int64Array, StringArray};
    use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;

    let root = tempfile::tempdir()?;
    let db = root.path().join("patina.db");
    let pool = patina_activity::open_database(&db).await?;
    sqlx::raw_sql(
        "INSERT INTO sessions (id, app_name, exe_name, window_title, start_time, end_time, duration)
         VALUES (7, '  =1+1', 'APP.EXE', '  ', 1704100060000, 1704100120000, 60000);
         INSERT INTO anonymous_activity (id, start_time, end_time, observed_until)
         VALUES ('anon', 1704100200000, 1704100230000, 1704100230000);",
    )
    .execute(&pool)
    .await?;
    let storage = patina_activity::StorageOperations::new(
        root.path(),
        &db,
        pool.clone(),
        patina_activity::RecordingSignals::new(|| {}),
        tokio::runtime::Handle::current(),
    );
    for format in ["csv", "markdown", "parquet", "sqlite"] {
        let reply = storage
            .request(R::Export(ExportDataRequest {
                format: format.into(),
                output_path: root.path().join(format).to_string_lossy().into(),
                start_time: None,
                end_time: None,
                selected_fields: Some(
                    patina_activity::ALL_EXPORT_FIELDS
                        .iter()
                        .map(ToString::to_string)
                        .collect(),
                ),
            }))
            .await?;
        assert_eq!(response!(reply, ExportCount), 2);
    }

    let mut csv = csv::Reader::from_path(root.path().join("csv"))?;
    let headers = csv.headers()?.clone();
    let rows = csv.records().collect::<Result<Vec<_>, _>>()?;
    let index = |key| headers.iter().position(|field| field == key).unwrap();
    assert_eq!(
        (&rows[0][index("record_type")], &rows[0][index("app_name")]),
        ("session", "'  =1+1")
    );
    assert_eq!(
        (
            &rows[0][index("window_title")],
            &rows[0][index("source_key")]
        ),
        ("  ", "app.exe")
    );
    assert!(!headers.iter().any(|field| field == "page_title"));
    assert_eq!(
        (
            &rows[1][index("record_type")],
            &rows[1][index("duration_minutes")]
        ),
        ("anonymous", "0.5")
    );

    let markdown = fs::read_to_string(root.path().join("markdown"))?;
    assert!(markdown.starts_with("# Patina 活动记录\n"));
    let rows: Vec<_> = markdown
        .lines()
        .filter(|line| line.starts_with("| session |") || line.starts_with("| anonymous |"))
        .collect();
    assert_eq!(rows.len(), 2);
    assert!(rows[0].starts_with("| session |") && rows[0].contains("|   =1+1 | APP.EXE | — |"));
    assert!(rows[1].contains("| 0.5 |"));

    let batch =
        ParquetRecordBatchReaderBuilder::try_new(fs::File::open(root.path().join("parquet"))?)?
            .build()?
            .next()
            .unwrap()?;
    let ids = batch
        .column_by_name("session_id")
        .unwrap()
        .as_any()
        .downcast_ref::<Int64Array>()
        .unwrap();
    assert_eq!(ids.iter().collect::<Vec<_>>(), [Some(7), None]);
    let titles = batch
        .column_by_name("window_title")
        .unwrap()
        .as_any()
        .downcast_ref::<StringArray>()
        .unwrap();
    assert_eq!(titles.iter().collect::<Vec<_>>(), [Some("  "), None]);
    let minutes = batch
        .column_by_name("duration_minutes")
        .unwrap()
        .as_any()
        .downcast_ref::<Float64Array>()
        .unwrap();
    assert_eq!(minutes.iter().collect::<Vec<_>>(), [Some(1.0), Some(0.5)]);
    assert_eq!(
        batch.num_columns(),
        patina_activity::ALL_EXPORT_FIELDS.len()
    );

    let mut sqlite = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(root.path().join("sqlite"))
            .read_only(true),
    )
    .await?;
    let session: (i64, String, String) =
        sqlx::query_as("SELECT session_id, app_name, window_title FROM sessions")
            .fetch_one(&mut sqlite)
            .await?;
    assert_eq!(session, (7, "  =1+1".into(), "  ".into()));
    let archived_table_exported: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='web_activity_segments')",
    )
    .fetch_one(&mut sqlite)
    .await?;
    assert!(!archived_table_exported);
    let anonymous: (String, f64, Option<String>) =
        sqlx::query_as("SELECT record_type, duration_minutes, app_name FROM anonymous_activity")
            .fetch_one(&mut sqlite)
            .await?;
    assert_eq!(anonymous, ("anonymous".into(), 0.5, None));
    sqlite.close().await?;
    pool.close().await;
    Ok(())
}

#[test]
fn storage_round_trip_and_migration() -> Result<(), Error> {
    let root = tempfile::tempdir()?;
    let profile = root.path().join("profile");
    fs::create_dir(&profile)?;
    let profile = profile.canonicalize()?;
    let db = profile.join("patina.db");
    seed(&db)?;
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let pool = rt.block_on(patina_activity::open_database(&db))?;
    let storage = patina_activity::StorageOperations::new(
        &profile,
        &db,
        pool.clone(),
        patina_activity::RecordingSignals::new(|| {}),
        rt.handle().clone(),
    );
    let request = |r| rt.block_on(storage.request(r));
    let preferences = json!({"format":"parquet","mode":"week","fields":{"csv":["app_name"],"parquet":["start_time","end_time"]}});
    request(R::ExportPreferences(Some(serde_json::from_value(
        preferences.clone(),
    )?)))?;
    assert_eq!(
        serde_json::to_value(response!(
            request(R::ExportPreferences(None))?,
            ExportPreferences
        ))?,
        preferences
    );
    assert!(response!(request(R::Info)?, Info).install.is_absolute());
    for format in ["csv", "markdown", "parquet", "sqlite"] {
        let path = root.path().join(format!("history.{format}"));
        assert!(
            response!(
                request(R::Export(ExportDataRequest {
                    format: format.into(),
                    output_path: path.to_string_lossy().into(),
                    start_time: None,
                    end_time: None,
                    selected_fields: None
                }))?,
                ExportCount
            ) > 0
        );
        assert!(path.metadata()?.len() > 0);
    }
    assert!(request(R::Backup(db.clone())).is_err());
    let archive = root.path().join("snapshot.zip");
    request(R::Backup(archive.clone()))?;
    let count = || {
        rt.block_on(sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM sessions").fetch_one(&pool))
    };
    assert_eq!(count()?, 2);
    rt.block_on(sqlx::query("DELETE FROM sessions WHERE exe_name='writer.exe'").execute(&pool))?;
    assert_eq!(count()?, 1);
    let preview = response!(
        request(R::PreviewRestore(archive.to_string_lossy().into()))?,
        Restore
    );
    assert!(matches!(
        request(R::Restore {
            hash: "bad".into(),
            replace: false
        }),
        Err(patina_activity::ActivityError::Conflict(_))
    ));
    request(R::Restore {
        hash: preview.preview.hash,
        replace: false,
    })?;
    assert_eq!(count()?, 2);
    rt.block_on(sqlx::query("DELETE FROM sessions").execute(&pool))?;
    let preview = response!(
        request(R::PreviewRestore(archive.to_string_lossy().into()))?,
        Restore
    );
    request(R::Restore {
        hash: preview.preview.hash,
        replace: true,
    })?;
    assert_eq!(count()?, 2);
    rt.block_on(
        sqlx::query("UPDATE sessions SET start_time=0 WHERE exe_name='writer.exe'").execute(&pool),
    )?;
    request(R::Cleanup(180))?;
    assert_eq!(count()?, 1);
    let next = root.path().join("moved");
    fs::create_dir(&next)?;
    let target = next.join("Patina");
    fs::create_dir(&target)?;
    fs::create_dir_all(profile.join("backups"))?;
    fs::write(profile.join("backups/sample.zip"), b"saved-backup")?;
    let preview_move = response!(request(R::PreviewMove(Some(next.clone())))?, Move);
    assert_eq!(preview_move.to, target.canonicalize()?);
    let next = target;
    let occupied = next.join("patina.db");
    fs::write(&occupied, b"keep")?;
    assert!(request(R::Move(Some(next.clone()))).is_err());
    assert_eq!(fs::read(&occupied)?, b"keep");
    fs::remove_file(&occupied)?;
    request(R::Move(Some(next.clone())))?;
    rt.block_on(pool.close());
    drop(storage);
    // A file created by another process after confirmation must survive restart.
    fs::write(&occupied, b"keep")?;
    assert_eq!(patina_activity::prepare_database_for_startup(&profile)?, db);
    assert_eq!(fs::read(&occupied)?, b"keep");
    let state: serde_json::Value =
        serde_json::from_slice(&fs::read(profile.join("database-location.json"))?)?;
    assert!(state["pending"].is_null());
    assert!(state["move_error"].is_string());
    fs::remove_file(&occupied)?;
    // Resume after the new DB has been published but the active pointer still names the source.
    let stage = next.join(".patina-move-fixture");
    fs::copy(&db, &stage)?;
    fs::hard_link(&stage, &occupied)?;
    fs::write(
        profile.join("database-location.json"),
        serde_json::to_vec(&json!({"active":profile,"pending":next,"staged":stage}))?,
    )?;
    let moved = patina_activity::prepare_database_for_startup(&profile)
        .map_err(|e| format!("apply directory move: {e}"))?;
    assert_eq!(moved.canonicalize()?, occupied.canonicalize()?);
    assert_eq!(fs::read(next.join("backups/sample.zip"))?, b"saved-backup");
    assert!(!profile.join("backups/sample.zip").exists());
    let moved_pool = rt.block_on(patina_activity::open_database(&moved))?;
    let moved_storage = patina_activity::StorageOperations::new(
        &profile,
        &moved,
        moved_pool.clone(),
        patina_activity::RecordingSignals::new(|| {}),
        rt.handle().clone(),
    );
    rt.block_on(moved_storage.request(R::Move(None)))?;
    rt.block_on(moved_pool.close());
    drop(moved_storage);
    assert_eq!(
        patina_activity::prepare_database_for_startup(&profile)?.canonicalize()?,
        db.canonicalize()?
    );
    assert_eq!(
        fs::read(profile.join("backups/sample.zip"))?,
        b"saved-backup"
    );
    let roaming = root.path().join("another-user-path");
    fs::rename(&profile, &roaming)?;
    let roaming = roaming.canonicalize()?;
    assert_eq!(
        patina_activity::prepare_database_for_startup(&roaming)?,
        roaming.join("patina.db")
    );
    patina_storage::location::schedule_storage_move(&roaming, Some(&next))?;
    assert_eq!(
        patina_activity::prepare_database_for_startup(&roaming)?,
        occupied.canonicalize()?
    );
    assert_eq!(fs::read(next.join("backups/sample.zip"))?, b"saved-backup");
    Ok(())
}
