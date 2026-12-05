use super::desktop::{RecordingSignals, TrackingHost};
use crate::data::{backup, export, user_data_maintenance as cleanup};
use patina_activity_model::views::storage::{
    MovePreview, RestorePreview, StorageInfo, StorageReply,
};
use sqlx::SqlitePool;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::sync::Mutex;

pub use patina_activity_model::StorageRequest;
pub use patina_storage::location::prepare_database_for_startup;
use patina_storage::location::{
    directory_size_bytes, load_location, location_file_path, resolve_destination,
    restore_database_in_place,
};

pub(super) struct Storage {
    profile: PathBuf,
    database: PathBuf,
    operation: Mutex<()>,
    install_bytes: tokio::sync::OnceCell<u64>,
    prepared: Mutex<Option<(String, PathBuf)>>,
}
impl Storage {
    fn new(profile: &Path, database: &Path) -> Self {
        Self {
            profile: profile.into(),
            database: database.into(),
            operation: Default::default(),
            install_bytes: Default::default(),
            prepared: Default::default(),
        }
    }
    fn protect(&self, path: &Path) -> Result<(), String> {
        if path.exists()
            && same_file::is_same_file(path, &self.database).map_err(|e| e.to_string())?
        {
            return Err("Cannot overwrite active database".into());
        }
        if !path.is_absolute() {
            return Err("Choose an absolute output path".into());
        }
        for p in [
            self.database.clone(),
            self.database.with_extension("db-wal"),
            self.database.with_extension("db-shm"),
            self.database.with_extension("db-journal"),
            location_file_path(&self.profile),
            self.profile.join("instance.lock"),
        ] {
            if export::common::paths_refer_to_same_file(path, &p) {
                return Err("Cannot overwrite active Patina storage".into());
            }
        }
        Ok(())
    }
}
#[derive(Clone)]
pub struct StorageOperations {
    storage: Arc<Storage>,
    pool: SqlitePool,
    signals: RecordingSignals,
    runtime: tokio::runtime::Handle,
}

impl StorageOperations {
    pub fn new(
        profile: &Path,
        database: &Path,
        pool: SqlitePool,
        signals: RecordingSignals,
        runtime: tokio::runtime::Handle,
    ) -> Self {
        Self {
            storage: Arc::new(Storage::new(profile, database)),
            pool,
            signals,
            runtime,
        }
    }
    pub async fn request(
        &self,
        request: StorageRequest,
    ) -> Result<StorageReply, crate::ActivityError> {
        let storage = self.storage.clone();
        let pool = self.pool.clone();
        let host = self.signals.clone();
        self.runtime
            .spawn(async move { storage.execute(&pool, &host, request).await })
            .await
            .map_err(|error| crate::ActivityError::Rejected(error.to_string()))?
    }
}

impl Storage {
    async fn execute(
        &self,
        pool: &SqlitePool,
        host: &RecordingSignals,
        request: StorageRequest,
    ) -> Result<StorageReply, crate::ActivityError> {
        let _operation = self.operation.lock().await;
        let s = self;
        use StorageRequest::*;
        let value = match request {
            ExportPreferences(value) => {
                if let Some(value) = value {
                    sqlx::query("INSERT INTO settings(key,value) VALUES('__export_preferences',?) ON CONFLICT(key) DO UPDATE SET value=excluded.value")
                        .bind(serde_json::to_string(&value).map_err(|e| e.to_string())?).execute(pool).await.map_err(|e| e.to_string())?;
                    StorageReply::Done
                } else {
                    StorageReply::ExportPreferences(
                        sqlx::query_scalar::<_, String>(
                            "SELECT value FROM settings WHERE key='__export_preferences'",
                        )
                        .fetch_optional(pool)
                        .await
                        .map_err(|e| e.to_string())?
                        .and_then(|v| serde_json::from_str(&v).ok()),
                    )
                }
            }
            Info => {
                let install = std::env::current_exe()
                    .map_err(|e| e.to_string())?
                    .parent()
                    .ok_or("no install directory")?
                    .to_owned();
                let bytes = [
                    s.database.clone(),
                    s.database.with_extension("db-wal"),
                    s.database.with_extension("db-shm"),
                ]
                .iter()
                .filter_map(|p| p.metadata().ok())
                .map(|m| m.len())
                .sum::<u64>();
                let location = load_location(&s.profile)?;
                let install_bytes = *s
                    .install_bytes
                    .get_or_try_init(|| async {
                        let directory = install.clone();
                        let profile = s.profile.clone();
                        let data = s.database.parent().unwrap_or(&profile).to_owned();
                        tokio::task::spawn_blocking(move || {
                            directory_size_bytes(&directory, &[&data, &profile])
                        })
                        .await
                        .map_err(|e| e.to_string())
                    })
                    .await?;
                StorageReply::Info(StorageInfo {
                    install,
                    install_bytes,
                    data: s.database.parent().map(Path::to_owned),
                    default: s.profile.clone(),
                    bytes,
                    pending: location.pending,
                    move_error: location.move_error,
                })
            }
            PreviewMove(directory) => {
                let target = resolve_destination(&s.profile, directory.as_deref())?;
                StorageReply::Move(MovePreview {
                    from: s.database.parent().map(Path::to_owned),
                    to: target,
                })
            }
            Move(directory) => {
                patina_storage::location::schedule_storage_move(&s.profile, directory.as_deref())?;
                StorageReply::Done
            }
            Export(r) => {
                let path = Path::new(&r.output_path);
                s.protect(path)?;
                let tmp = tempfile::NamedTempFile::new_in(
                    path.parent().ok_or("invalid output directory")?,
                )
                .map_err(|e| e.to_string())?
                .into_temp_path();
                let count = export::write::write_export(
                    pool,
                    &s.database,
                    export::write::ExportDataRequest {
                        output_path: tmp.to_string_lossy().into_owned(),
                        ..r.clone()
                    },
                )
                .await?;
                tmp.persist(path).map_err(|e| e.to_string())?;
                StorageReply::ExportCount(count)
            }
            Backup(path) => {
                s.protect(&path)?;
                StorageReply::Backup(
                    backup::write_snapshot_archive(pool, &path, env!("CARGO_PKG_VERSION")).await?,
                )
            }
            PreviewRestore(path) => {
                let p = backup::preview(&path).await?;
                let file_path = PathBuf::from(&path);
                *s.prepared.lock().await = Some((p.hash.clone(), path.into()));
                StorageReply::Restore(RestorePreview {
                    preview: p,
                    file_path,
                })
            }
            Restore { hash, replace } => {
                let mut selected = s.prepared.lock().await;
                let (expected, path) = selected.as_ref().ok_or("Preview the backup first")?;
                if expected != &hash {
                    return Err(crate::ActivityError::Conflict(
                        "Backup preview expired".into(),
                    ));
                }
                let source = backup::prepare_snapshot_source(
                    path.to_str().ok_or("Invalid path")?,
                    Some(&hash),
                )
                .map_err(|e| e.to_string())?;
                let cand = backup::prepare_snapshot_backup(&source.path).await?;
                let _lock = host.projection().transition.lock().await;
                let src = crate::data::sqlite_pool::open_single_connection_sqlite_pool(
                    &cand.db_path,
                    false,
                )
                .await?;
                if replace {
                    restore_database_in_place(pool, &src).await?;
                    src.close().await;
                } else {
                    backup::merge_snapshot_backup(src, pool).await?;
                }
                host.titles().invalidate_app_overrides();
                host.projection().note_tracking_policy_change();
                host.notify();
                selected.take();
                StorageReply::Done
            }
            Cleanup(days) => {
                if ![7, 15, 30, 60, 90, 180].contains(&days) {
                    return Err("Invalid cleanup range".into());
                }
                let _lock = host.projection().transition.lock().await;
                let cutoff = crate::platform::clock::unix_timestamp_millis_i64()
                    - i64::from(days) * 86_400_000;
                cleanup::delete_sessions_before_in_pool(pool, cutoff)
                    .await
                    .map_err(|e| e.to_string())?;
                host.notify();
                StorageReply::Done
            }
        };
        Ok(value)
    }
}
