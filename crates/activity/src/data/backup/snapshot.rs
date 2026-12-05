use crate::data::schema;
use crate::domain::backup::{BackupPreview, CURRENT_BACKUP_VERSION};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::{Pool, Row, Sqlite};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use zip::read::ZipReadOptions;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

#[cfg(test)]
mod merge_tests;
mod restore;

pub(crate) use restore::{merge_snapshot_backup, prepare_snapshot_backup};

pub(super) const SNAPSHOT_FORMAT: &str = "PatinaSQLiteSnapshot-2";
const MANIFEST_ENTRY: &str = "manifest.json";
const CHECKSUMS_ENTRY: &str = "checksums.json";
const DATABASE_ENTRY: &str = "database/patina.db";
const MAX_METADATA_BYTES: u64 = 256 * 1024;
pub(crate) const MAX_DATABASE_BYTES: u64 = 512 * 1024 * 1024;
static UNIQUE_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SnapshotManifest {
    format: String,
    product: String,
    created_at_ms: u64,
    app_version: String,
    database: SnapshotDatabaseManifest,
    restore: SnapshotRestoreManifest,
    counts: SnapshotCounts,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SnapshotDatabaseManifest {
    path: String,
    size_bytes: u64,
    sha256: String,
    schema_version: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SnapshotRestoreManifest {
    strategies: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
struct SnapshotCounts {
    anonymous_activity: usize,
    sessions: usize,
    title_samples: usize,
    settings: usize,
    icon_cache: usize,
}

#[derive(Debug, Serialize, Deserialize)]
struct SnapshotChecksums {
    algorithm: String,
    files: BTreeMap<String, String>,
}

pub(crate) struct ExtractedSnapshot {
    work_dir: PathBuf,
    pub(crate) db_path: PathBuf,
    pub(crate) preview: BackupPreview,
}

impl Drop for ExtractedSnapshot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.work_dir);
    }
}

fn now_ms() -> u64 {
    crate::platform::clock::unix_timestamp_millis_u64()
}

fn unique_suffix() -> String {
    format!(
        "{}-{}-{}",
        std::process::id(),
        now_ms(),
        UNIQUE_COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

pub(super) fn create_private_work_dir(parent: &Path, label: &str) -> Result<PathBuf, String> {
    for _ in 0..8 {
        let dir = parent.join(format!(".{label}-{}", unique_suffix()));
        match fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(format!(
                    "failed to create backup work directory `{}`: {error}",
                    dir.display()
                ))
            }
        }
    }
    Err("failed to allocate a unique backup work directory".to_string())
}

fn sha256_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

pub(super) fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file = File::open(path)
        .map_err(|error| format!("failed to open `{}` for hashing: {error}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| format!("failed to hash `{}`: {error}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

async fn open_snapshot_pool(path: &Path, read_only: bool) -> Result<Pool<Sqlite>, String> {
    let options = SqliteConnectOptions::new()
        .filename(path)
        .read_only(read_only)
        .create_if_missing(false)
        .pragma("busy_timeout", "5000")
        .pragma("foreign_keys", "ON");
    SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .map_err(|error| format!("failed to open backup sqlite snapshot: {error}"))
}

pub(super) async fn validate_sqlite(pool: &Pool<Sqlite>, full: bool) -> Result<(), String> {
    let pragma = if full {
        "PRAGMA integrity_check"
    } else {
        "PRAGMA quick_check"
    };
    let rows = sqlx::query(pragma)
        .fetch_all(pool)
        .await
        .map_err(|error| format!("failed to check backup sqlite integrity: {error}"))?;
    if rows.is_empty()
        || rows
            .iter()
            .any(|row| row.try_get::<String, _>(0).ok().as_deref() != Some("ok"))
    {
        return Err("backup sqlite integrity check failed".to_string());
    }

    let foreign_key_rows = sqlx::query("PRAGMA foreign_key_check")
        .fetch_all(pool)
        .await
        .map_err(|error| format!("failed to check backup sqlite foreign keys: {error}"))?;
    if !foreign_key_rows.is_empty() {
        return Err("backup sqlite foreign key check failed".to_string());
    }
    Ok(())
}

async fn count_table(pool: &Pool<Sqlite>, table: &str) -> Result<usize, String> {
    let query = match table {
        "anonymous_activity" => "SELECT COUNT(*) FROM anonymous_activity",
        "sessions" => "SELECT COUNT(*) FROM sessions",
        "session_title_samples" => "SELECT COUNT(*) FROM session_title_samples",
        "settings" => "SELECT COUNT(*) FROM settings",
        "icon_cache" => "SELECT COUNT(*) FROM icon_cache",
        _ => return Err(format!("unsupported backup count table `{table}`")),
    };
    let value: i64 = sqlx::query_scalar(query)
        .fetch_one(pool)
        .await
        .map_err(|error| format!("failed to count backup table `{table}`: {error}"))?;
    usize::try_from(value).map_err(|_| format!("invalid row count for `{table}`"))
}

async fn read_counts(pool: &Pool<Sqlite>) -> Result<SnapshotCounts, String> {
    Ok(SnapshotCounts {
        anonymous_activity: count_table(pool, "anonymous_activity").await?,
        sessions: count_table(pool, "sessions").await?,
        title_samples: count_table(pool, "session_title_samples").await?,
        settings: count_table(pool, "settings").await?,
        icon_cache: count_table(pool, "icon_cache").await?,
    })
}

fn preview_from_manifest(manifest: &SnapshotManifest, supported: bool) -> BackupPreview {
    BackupPreview {
        hash: String::new(),
        format_kind: "sqlite_snapshot".to_string(),
        version: CURRENT_BACKUP_VERSION,
        exported_at_ms: manifest.created_at_ms,
        schema_version: u32::try_from(manifest.database.schema_version).unwrap_or_default(),
        app_version: manifest.app_version.clone(),
        restore_supported: supported,
        restore_message: if supported {
            "当前版本可以恢复此备份。"
        } else {
            "当前版本无法恢复此数据库格式。"
        }
        .to_string(),
        session_count: manifest.counts.sessions,
        anonymous_count: manifest.counts.anonymous_activity,
        title_sample_count: manifest.counts.title_samples,
        setting_count: manifest.counts.settings,
        icon_cache_count: manifest.counts.icon_cache,
    }
}

async fn inspect_database(
    path: &Path,
    full: bool,
) -> Result<(i64, Option<SnapshotCounts>), String> {
    let pool = open_snapshot_pool(path, true).await?;
    let result = async {
        validate_sqlite(&pool, full).await?;
        let version = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(&pool)
            .await
            .map_err(|error| format!("无法读取备份数据库版本：{error}"))?;
        let counts = if version == schema::SCHEMA_VERSION {
            Some(read_counts(&pool).await?)
        } else {
            None
        };
        Ok((version, counts))
    }
    .await;
    pool.close().await;
    result
}

#[cfg(target_os = "windows")]
fn publish_archive_atomically(replacement: &Path, target: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };

    let target_wide = target
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    let replacement_wide = replacement
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    unsafe {
        MoveFileExW(
            PCWSTR(replacement_wide.as_ptr()),
            PCWSTR(target_wide.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    }
    .map_err(|error| format!("failed to atomically replace existing backup file: {error}"))
}

#[cfg(not(target_os = "windows"))]
fn publish_archive_atomically(replacement: &Path, target: &Path) -> Result<(), String> {
    fs::rename(replacement, target)
        .map_err(|error| format!("failed to publish snapshot backup: {error}"))
}

fn write_zip_entry<W: Write + std::io::Seek>(
    zip: &mut ZipWriter<W>,
    name: &str,
    bytes: &[u8],
) -> Result<(), String> {
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    zip.start_file(name, options)
        .map_err(|error| format!("failed to start snapshot archive entry `{name}`: {error}"))?;
    zip.write_all(bytes)
        .map_err(|error| format!("failed to write snapshot archive entry `{name}`: {error}"))
}

pub(crate) async fn write_snapshot_archive(
    pool: &Pool<Sqlite>,
    target: &Path,
    app_version: &str,
) -> Result<BackupPreview, String> {
    let _timing = crate::data::sqlite_pool::diagnostics::start(
        crate::data::sqlite_pool::diagnostics::Phase::Backup,
    );
    let parent = target
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)
        .map_err(|error| format!("failed to create backup target directory: {error}"))?;
    let work_dir = create_private_work_dir(parent, "patina-snapshot")?;
    let db_path = work_dir.join("patina.db");
    let archive_path = work_dir.join("backup.zip");
    let result = async {
        sqlx::query("VACUUM INTO ?")
            .bind(db_path.to_string_lossy().to_string())
            .execute(pool)
            .await
            .map_err(|error| format!("failed to create consistent sqlite snapshot: {error}"))?;

        let (schema_version, counts) = inspect_database(&db_path, true).await?;
        let counts = counts.ok_or("无法备份此数据库版本")?;
        let size_bytes = fs::metadata(&db_path)
            .map_err(|error| format!("failed to read sqlite snapshot metadata: {error}"))?
            .len();
        let database_sha256 = sha256_file(&db_path)?;
        let manifest = SnapshotManifest {
            format: SNAPSHOT_FORMAT.to_string(),
            product: "Patina".to_string(),
            created_at_ms: now_ms(),
            app_version: app_version.to_string(),
            database: SnapshotDatabaseManifest {
                path: DATABASE_ENTRY.to_string(),
                size_bytes,
                sha256: database_sha256.clone(),
                schema_version,
            },
            restore: SnapshotRestoreManifest {
                strategies: vec!["replace".to_string(), "merge".to_string()],
            },
            counts,
        };
        let manifest_bytes = serde_json::to_vec_pretty(&manifest)
            .map_err(|error| format!("failed to serialize snapshot manifest: {error}"))?;
        let mut checksum_files = BTreeMap::new();
        checksum_files.insert(MANIFEST_ENTRY.to_string(), sha256_bytes(&manifest_bytes));
        checksum_files.insert(DATABASE_ENTRY.to_string(), database_sha256);
        let checksum_bytes = serde_json::to_vec_pretty(&SnapshotChecksums {
            algorithm: "sha256".to_string(),
            files: checksum_files,
        })
        .map_err(|error| format!("failed to serialize snapshot checksums: {error}"))?;

        let archive_file = File::create(&archive_path)
            .map_err(|error| format!("failed to create snapshot archive: {error}"))?;
        let mut zip = ZipWriter::new(archive_file);
        write_zip_entry(&mut zip, MANIFEST_ENTRY, &manifest_bytes)?;
        zip.start_file(
            DATABASE_ENTRY,
            SimpleFileOptions::default().compression_method(CompressionMethod::Deflated),
        )
        .map_err(|error| format!("failed to start snapshot database entry: {error}"))?;
        let mut db_file = File::open(&db_path)
            .map_err(|error| format!("failed to open sqlite snapshot: {error}"))?;
        std::io::copy(&mut db_file, &mut zip)
            .map_err(|error| format!("failed to archive sqlite snapshot: {error}"))?;
        write_zip_entry(&mut zip, CHECKSUMS_ENTRY, &checksum_bytes)?;
        let archive_file = zip
            .finish()
            .map_err(|error| format!("failed to finish snapshot archive: {error}"))?;
        archive_file
            .sync_all()
            .map_err(|error| format!("failed to flush snapshot archive: {error}"))?;

        let inspected = extract_snapshot_archive(&archive_path, false).await?;
        if !inspected.preview.restore_supported {
            return Err(
                "generated sqlite snapshot is not restorable by this app version".to_string(),
            );
        }
        let preview = inspected.preview.clone();
        drop(inspected);
        publish_archive_atomically(&archive_path, target)?;
        Ok(preview)
    }
    .await;
    let _ = fs::remove_dir_all(&work_dir);
    result
}

fn read_metadata_entry(archive: &mut ZipArchive<File>, name: &str) -> Result<Vec<u8>, String> {
    let entry = archive
        .by_name_with_options(name, ZipReadOptions::new().enforce_header_consistency(true))
        .map_err(|error| format!("snapshot archive is missing `{name}`: {error}"))?;
    if entry.size() > MAX_METADATA_BYTES {
        return Err(format!("snapshot metadata entry `{name}` is too large"));
    }
    let mut bytes = Vec::with_capacity(entry.size() as usize);
    entry
        .take(MAX_METADATA_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("failed to read snapshot entry `{name}`: {error}"))?;
    if bytes.len() as u64 > MAX_METADATA_BYTES {
        return Err(format!("snapshot metadata entry `{name}` is too large"));
    }
    Ok(bytes)
}

pub(super) fn is_snapshot_archive(path: &Path) -> Result<bool, String> {
    let mut file = File::open(path)
        .map_err(|error| format!("failed to open backup file `{}`: {error}", path.display()))?;
    let mut magic = [0_u8; 2];
    if file.read_exact(&mut magic).is_err() || magic != *b"PK" {
        return Ok(false);
    }
    file.rewind()
        .map_err(|error| format!("failed to inspect backup file: {error}"))?;
    let mut archive = ZipArchive::new(file).map_err(|error| {
        format!(
            "failed to open backup archive `{}`: {error}",
            path.display()
        )
    })?;
    let manifest_bytes = match read_metadata_entry(&mut archive, MANIFEST_ENTRY) {
        Ok(bytes) => bytes,
        Err(_) => return Ok(false),
    };
    let value: serde_json::Value = serde_json::from_slice(&manifest_bytes)
        .map_err(|error| format!("failed to parse backup manifest: {error}"))?;
    Ok(value.get("format").and_then(|value| value.as_str()) == Some(SNAPSHOT_FORMAT))
}

pub(super) async fn extract_snapshot_archive(
    backup_path: &Path,
    full_check: bool,
) -> Result<ExtractedSnapshot, String> {
    let parent = std::env::temp_dir();
    let work_dir = create_private_work_dir(&parent, "patina-restore")?;
    let db_path = work_dir.join("patina.db");
    let result = async {
        let file = File::open(backup_path).map_err(|error| {
            format!(
                "failed to open backup file `{}`: {error}",
                backup_path.display()
            )
        })?;
        let mut archive = ZipArchive::new(file).map_err(|error| {
            format!(
                "failed to open backup archive `{}`: {error}",
                backup_path.display()
            )
        })?;
        if archive.len() != 3 {
            return Err("snapshot archive has an unexpected file set".to_string());
        }
        let mut names = BTreeSet::new();
        for index in 0..archive.len() {
            let entry = archive
                .by_index_with_options(
                    index,
                    ZipReadOptions::new().enforce_header_consistency(true),
                )
                .map_err(|error| format!("failed to inspect snapshot archive: {error}"))?;
            let name = entry
                .name()
                .map_err(|error| format!("snapshot archive has an invalid path: {error}"))?
                .into_owned();
            if entry.enclosed_name().is_none() || !names.insert(name) {
                return Err("snapshot archive contains an unsafe or duplicate path".to_string());
            }
        }
        let expected = BTreeSet::from([
            MANIFEST_ENTRY.to_string(),
            CHECKSUMS_ENTRY.to_string(),
            DATABASE_ENTRY.to_string(),
        ]);
        if names != expected {
            return Err("snapshot archive has an unexpected file set".to_string());
        }
        let manifest_bytes = read_metadata_entry(&mut archive, MANIFEST_ENTRY)?;
        let checksum_bytes = read_metadata_entry(&mut archive, CHECKSUMS_ENTRY)?;
        let manifest: SnapshotManifest = serde_json::from_slice(&manifest_bytes)
            .map_err(|error| format!("failed to parse snapshot manifest: {error}"))?;
        let checksums: SnapshotChecksums = serde_json::from_slice(&checksum_bytes)
            .map_err(|error| format!("failed to parse snapshot checksums: {error}"))?;
        if manifest.format != SNAPSHOT_FORMAT
            || manifest.product != "Patina"
            || manifest.database.path != DATABASE_ENTRY
            || checksums.algorithm != "sha256"
            || manifest.restore.strategies != vec!["replace".to_string(), "merge".to_string()]
        {
            return Err("snapshot manifest is not supported".to_string());
        }
        let checksum_names = checksums.files.keys().cloned().collect::<BTreeSet<_>>();
        let expected_checksum_names =
            BTreeSet::from([MANIFEST_ENTRY.to_string(), DATABASE_ENTRY.to_string()]);
        if checksum_names != expected_checksum_names {
            return Err("snapshot checksum file set is invalid".to_string());
        }
        let expected_manifest = checksums
            .files
            .get(MANIFEST_ENTRY)
            .ok_or_else(|| "snapshot manifest checksum is missing".to_string())?;
        if expected_manifest != &sha256_bytes(&manifest_bytes) {
            return Err("snapshot manifest checksum mismatch".to_string());
        }
        let db_entry = archive
            .by_name(DATABASE_ENTRY)
            .map_err(|error| format!("snapshot database is missing: {error}"))?;
        if db_entry.size() == 0
            || db_entry.size() > MAX_DATABASE_BYTES
            || db_entry.size() != manifest.database.size_bytes
        {
            return Err("snapshot database size is invalid".to_string());
        }
        let mut output = File::create(&db_path)
            .map_err(|error| format!("failed to create extracted snapshot database: {error}"))?;
        let copied = std::io::copy(&mut db_entry.take(MAX_DATABASE_BYTES + 1), &mut output)
            .map_err(|error| format!("failed to extract snapshot database: {error}"))?;
        if copied != manifest.database.size_bytes || copied > MAX_DATABASE_BYTES {
            return Err("snapshot database extracted size is invalid".to_string());
        }
        output
            .sync_all()
            .map_err(|error| format!("failed to flush extracted snapshot database: {error}"))?;
        let digest = sha256_file(&db_path)?;
        let checksum_digest = checksums
            .files
            .get(DATABASE_ENTRY)
            .ok_or_else(|| "snapshot database checksum is missing".to_string())?;
        if digest != manifest.database.sha256 || &digest != checksum_digest {
            return Err("snapshot database checksum mismatch".to_string());
        }
        let (version, counts) = inspect_database(&db_path, full_check).await?;
        if version != manifest.database.schema_version
            || counts
                .as_ref()
                .is_some_and(|counts| counts != &manifest.counts)
        {
            return Err("备份数据库与清单不符".into());
        }
        let supported = counts.is_some();
        let preview = preview_from_manifest(&manifest, supported);
        Ok(ExtractedSnapshot {
            work_dir: work_dir.clone(),
            db_path: db_path.clone(),
            preview,
        })
    }
    .await;
    if result.is_err() {
        let _ = fs::remove_dir_all(&work_dir);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::FutureExt;
    use std::panic::AssertUnwindSafe;

    pub(super) struct SnapshotTestDirectory(pub(super) PathBuf);

    impl SnapshotTestDirectory {
        pub(super) fn new(label: &str) -> Self {
            let parent = std::env::temp_dir()
                .canonicalize()
                .expect("resolve temporary directory");
            Self(create_private_work_dir(&parent, label).expect("create test directory"))
        }
    }

    impl Drop for SnapshotTestDirectory {
        fn drop(&mut self) {
            let resolved = match self.0.canonicalize() {
                Ok(path) => path,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
                Err(error) => {
                    eprintln!("failed to resolve snapshot test directory for cleanup: {error}");
                    return;
                }
            };
            if resolved != self.0
                || resolved.parent() != std::env::temp_dir().canonicalize().ok().as_deref()
            {
                eprintln!(
                    "snapshot test directory moved outside its owned temporary path; retaining it"
                );
                return;
            }
            if let Err(error) = fs::remove_dir_all(resolved) {
                eprintln!("failed to clean snapshot test directory: {error}");
            }
        }
    }

    #[test]
    fn snapshot_format_is_explicit_and_not_the_legacy_format() {
        assert_eq!(SNAPSHOT_FORMAT, "PatinaSQLiteSnapshot-2");
        assert_ne!(SNAPSHOT_FORMAT, "PatinaBackup");
    }

    #[test]
    fn sha256_is_stable() {
        assert_eq!(
            sha256_bytes(b"patina"),
            "d94f56e94b0baa931ff993ad4fb39e4726e3ff182e889e8c9003cdd6e6b0b484"
        );
    }

    #[tokio::test]
    async fn snapshot_archive_round_trips_a_consistent_database() {
        let work_dir = SnapshotTestDirectory::new("patina-snapshot-test");
        let db_path = work_dir.0.join("source.db");
        let archive_path = work_dir.0.join("backup.zip");
        let mut pools = Vec::new();
        // Keep the extracted directory alive until every registered SQLite pool has closed.
        let mut extracted = None;
        let outcome = AssertUnwindSafe(async {
            let pool = crate::data::sqlite_pool::open_single_connection_sqlite_pool(&db_path, true)
                .await
                .expect("open source database");
            pools.push(pool.clone());
            crate::data::sqlite_pool::prepare_pool_schema(&pool, &db_path)
                .await
                .expect("prepare source schema");
            sqlx::query("INSERT INTO settings (key, value) VALUES ('snapshot-test', 'preserved')")
                .execute(&pool)
                .await
                .expect("insert source row");
            crate::data::repositories::anonymous_activity::observe(&pool, 30)
                .await
                .unwrap();
            crate::data::repositories::anonymous_activity::seal(&pool, 60)
                .await
                .unwrap();
            let anonymous =
                crate::data::repositories::anonymous_activity::read_range(&pool, 0, 100)
                    .await
                    .unwrap();
            assert_eq!(read_counts(&pool).await.unwrap().anonymous_activity, 1);

            let preview = write_snapshot_archive(&pool, &archive_path, "test")
                .await
                .expect("write snapshot archive");
            assert_eq!(preview.format_kind, "sqlite_snapshot");
            assert_eq!(preview.setting_count, 1);

            extracted = Some(
                extract_snapshot_archive(&archive_path, true)
                    .await
                    .expect("extract snapshot archive"),
            );
            let restored_pool = open_snapshot_pool(&extracted.as_ref().unwrap().db_path, true)
                .await
                .expect("open extracted database");
            pools.push(restored_pool.clone());
            let value: String =
                sqlx::query_scalar("SELECT value FROM settings WHERE key = 'snapshot-test'")
                    .fetch_one(&restored_pool)
                    .await
                    .expect("read extracted row");
            assert_eq!(value, "preserved");
            assert_eq!(
                crate::data::repositories::anonymous_activity::read_range(&restored_pool, 0, 100)
                    .await
                    .unwrap(),
                anonymous
            );
        })
        .catch_unwind()
        .await;
        for pool in pools {
            pool.close().await;
        }
        drop(extracted);
        let cleanup = fs::remove_dir_all(&work_dir.0);
        drop(work_dir);
        if let Err(panic) = outcome {
            std::panic::resume_unwind(panic);
        }
        cleanup.expect("remove test directory");
    }

    #[test]
    fn publishing_over_an_existing_backup_keeps_the_target_path_valid() {
        let work_dir = SnapshotTestDirectory::new("patina-publish-test");
        let target = work_dir.0.join("backup.zip");
        let replacement = work_dir.0.join("replacement.zip");
        fs::write(&target, b"old").expect("write old backup");
        fs::write(&replacement, b"new").expect("write replacement backup");

        publish_archive_atomically(&replacement, &target).expect("replace backup atomically");

        assert_eq!(fs::read(&target).expect("read published backup"), b"new");
        assert!(!replacement.exists());
        fs::remove_dir_all(&work_dir.0).expect("remove test directory");
    }

    #[test]
    fn non_zip_files_are_not_misclassified_as_snapshots() {
        let work_dir = SnapshotTestDirectory::new("patina-format-test");
        let path = work_dir.0.join("legacy.json");
        fs::write(&path, br#"{"version":1}"#).expect("write legacy file");
        assert!(!is_snapshot_archive(&path).expect("inspect legacy file"));
        fs::remove_dir_all(&work_dir.0).expect("remove test directory");
    }

    #[tokio::test]
    async fn snapshot_reader_rejects_traversal_entries_before_extraction() {
        let work_dir = SnapshotTestDirectory::new("patina-unsafe-zip-test");
        let path = work_dir.0.join("unsafe.zip");
        let file = File::create(&path).expect("create unsafe archive");
        let mut zip = ZipWriter::new(file);
        let options = SimpleFileOptions::default();
        for name in ["../manifest.json", CHECKSUMS_ENTRY, DATABASE_ENTRY] {
            zip.start_file(name, options).expect("start unsafe entry");
            zip.write_all(b"invalid").expect("write unsafe entry");
        }
        zip.finish().expect("finish unsafe archive");

        let error = extract_snapshot_archive(&path, false)
            .await
            .err()
            .expect("unsafe archive must be rejected");
        assert!(error.contains("unsafe") || error.contains("unexpected file set"));
        fs::remove_dir_all(&work_dir.0).expect("remove test directory");
    }

    #[tokio::test]
    async fn snapshot_reader_rejects_inconsistent_local_header_names() {
        let work_dir = SnapshotTestDirectory::new("patina-header-consistency-test");
        let mut zip = ZipWriter::new(std::io::Cursor::new(Vec::new()));
        write_zip_entry(
            &mut zip,
            MANIFEST_ENTRY,
            br#"{"format":"PatinaSQLiteSnapshot-2"}"#,
        )
        .unwrap();
        write_zip_entry(&mut zip, CHECKSUMS_ENTRY, b"{}").unwrap();
        write_zip_entry(&mut zip, DATABASE_ENTRY, b"fixture").unwrap();
        let original = zip.finish().unwrap().into_inner();
        for name in [MANIFEST_ENTRY, CHECKSUMS_ENTRY, DATABASE_ENTRY] {
            let mut archive = ZipArchive::new(std::io::Cursor::new(&original)).unwrap();
            let offset = archive.by_name(name).unwrap().header_start() as usize;
            let mut bytes = original.clone();
            assert_eq!(&bytes[offset..offset + 4], b"PK\x03\x04");
            bytes[offset + 30] ^= 1;
            let path = work_dir.0.join("mismatched.zip");
            fs::write(&path, &bytes).unwrap();
            let error = extract_snapshot_archive(&path, false)
                .await
                .err()
                .expect("inconsistent headers must be rejected");
            assert!(error.contains("header inconsistency"), "{name}: {error}");
            if name == MANIFEST_ENTRY {
                assert!(!is_snapshot_archive(&path).unwrap());
            }
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
    }

    #[tokio::test]
    async fn snapshot_reader_rejects_duplicate_entries() {
        let work_dir = SnapshotTestDirectory::new("patina-duplicate-zip-test");
        let path = work_dir.0.join("duplicate.zip");
        let mut zip = ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default();
        for name in [MANIFEST_ENTRY, "manifesu.json", DATABASE_ENTRY] {
            zip.start_file(name, options)
                .expect("start duplicate entry");
            zip.write_all(b"invalid").expect("write duplicate entry");
        }
        let mut bytes = zip.finish().expect("finish duplicate archive").into_inner();
        for index in 0..bytes.len().saturating_sub(b"manifesu.json".len()) {
            if &bytes[index..index + b"manifesu.json".len()] == b"manifesu.json" {
                bytes[index..index + b"manifest.json".len()].copy_from_slice(b"manifest.json");
            }
        }
        fs::write(&path, bytes).expect("write duplicate archive");

        let error = extract_snapshot_archive(&path, false)
            .await
            .err()
            .expect("duplicate archive must be rejected");
        let normalized = error.to_ascii_lowercase();
        assert!(
            normalized.contains("duplicate") || normalized.contains("unexpected file set"),
            "{error}"
        );
        fs::remove_dir_all(&work_dir.0).expect("remove test directory");
    }

    #[tokio::test]
    async fn snapshot_reader_enforces_metadata_database_limits_and_hashes() {
        let work_dir = SnapshotTestDirectory::new("patina-snapshot-limits-test");
        let database = b"small database fixture rejected before SQLite parsing";
        for case in [
            "manifest-limit",
            "checksums-limit",
            "database-limit",
            "manifest-hash",
            "database-hash",
        ] {
            let declared_size = if case == "database-limit" {
                MAX_DATABASE_BYTES + 1
            } else {
                database.len() as u64
            };
            let database_hash = if case == "database-hash" {
                "0".repeat(64)
            } else {
                sha256_bytes(database)
            };
            let manifest = SnapshotManifest {
                format: SNAPSHOT_FORMAT.into(),
                product: "Patina".into(),
                created_at_ms: 1,
                app_version: "test".into(),
                database: SnapshotDatabaseManifest {
                    path: DATABASE_ENTRY.into(),
                    size_bytes: declared_size,
                    sha256: database_hash.clone(),
                    schema_version: schema::SCHEMA_VERSION,
                },
                restore: SnapshotRestoreManifest {
                    strategies: vec!["replace".into(), "merge".into()],
                },
                counts: SnapshotCounts::default(),
            };
            let mut manifest_bytes = serde_json::to_vec(&manifest).unwrap();
            let checksums = SnapshotChecksums {
                algorithm: "sha256".into(),
                files: BTreeMap::from([
                    (
                        MANIFEST_ENTRY.into(),
                        if case == "manifest-hash" {
                            "0".repeat(64)
                        } else {
                            sha256_bytes(&manifest_bytes)
                        },
                    ),
                    (DATABASE_ENTRY.into(), database_hash),
                ]),
            };
            let mut checksum_bytes = serde_json::to_vec(&checksums).unwrap();
            if case == "manifest-limit" {
                manifest_bytes = vec![b' '; MAX_METADATA_BYTES as usize + 1];
            }
            if case == "checksums-limit" {
                checksum_bytes = vec![b' '; MAX_METADATA_BYTES as usize + 1];
            }
            let mut zip = ZipWriter::new(std::io::Cursor::new(Vec::new()));
            write_zip_entry(&mut zip, MANIFEST_ENTRY, &manifest_bytes).unwrap();
            write_zip_entry(&mut zip, CHECKSUMS_ENTRY, &checksum_bytes).unwrap();
            write_zip_entry(&mut zip, DATABASE_ENTRY, database).unwrap();
            let mut bytes = zip.finish().unwrap().into_inner();
            if case == "database-limit" {
                // Keep both headers consistent while declaring an oversized database.
                let end = bytes.len() - 22;
                assert_eq!(&bytes[end..end + 4], b"PK\x05\x06");
                let mut cursor =
                    u32::from_le_bytes(bytes[end + 16..end + 20].try_into().unwrap()) as usize;
                let mut patched = 0;
                for _ in 0..3 {
                    assert_eq!(&bytes[cursor..cursor + 4], b"PK\x01\x02");
                    let name_len =
                        u16::from_le_bytes(bytes[cursor + 28..cursor + 30].try_into().unwrap())
                            as usize;
                    let extra_len =
                        u16::from_le_bytes(bytes[cursor + 30..cursor + 32].try_into().unwrap())
                            as usize;
                    let comment_len =
                        u16::from_le_bytes(bytes[cursor + 32..cursor + 34].try_into().unwrap())
                            as usize;
                    if &bytes[cursor + 46..cursor + 46 + name_len] == DATABASE_ENTRY.as_bytes() {
                        bytes[cursor + 24..cursor + 28]
                            .copy_from_slice(&(declared_size as u32).to_le_bytes());
                        let local =
                            u32::from_le_bytes(bytes[cursor + 42..cursor + 46].try_into().unwrap())
                                as usize;
                        assert_eq!(&bytes[local..local + 4], b"PK\x03\x04");
                        bytes[local + 22..local + 26]
                            .copy_from_slice(&(declared_size as u32).to_le_bytes());
                        patched += 1;
                    }
                    cursor += 46 + name_len + extra_len + comment_len;
                }
                assert_eq!(patched, 1);
                let mut inspected = ZipArchive::new(std::io::Cursor::new(&bytes)).unwrap();
                assert_eq!(
                    inspected.by_name(DATABASE_ENTRY).unwrap().size(),
                    MAX_DATABASE_BYTES + 1
                );
                assert!(
                    bytes.len() < 4096,
                    "fixture must not allocate a large database"
                );
            }
            let path = work_dir.0.join(format!("{case}.zip"));
            fs::write(&path, bytes).unwrap();
            let error = extract_snapshot_archive(&path, false)
                .await
                .err()
                .expect("invalid snapshot must be rejected");
            let expected = match case {
                "manifest-limit" => "snapshot metadata entry `manifest.json` is too large",
                "checksums-limit" => "snapshot metadata entry `checksums.json` is too large",
                "database-limit" => "snapshot database size is invalid",
                "manifest-hash" => "snapshot manifest checksum mismatch",
                "database-hash" => "snapshot database checksum mismatch",
                _ => unreachable!(),
            };
            assert_eq!(error, expected, "{case}");
        }
        let path = work_dir.0.clone();
        drop(work_dir);
        assert!(!path.exists());
    }
}
