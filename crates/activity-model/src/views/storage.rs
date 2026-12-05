use crate::backup;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
pub const DEFAULT_EXPORT_FIELDS: &[&str] = &[
    "record_type",
    "start_time",
    "end_time",
    "duration_ms",
    "app_name",
    "exe_name",
    "window_title",
];

pub const ALL_EXPORT_FIELDS: &[&str] = &[
    "record_type",
    "start_time",
    "end_time",
    "duration_ms",
    "app_name",
    "exe_name",
    "window_title",
    "local_date",
    "local_week",
    "local_month",
    "weekday",
    "start_hour",
    "duration_minutes",
    "source_key",
    "source_name",
    "session_id",
    "continuity_group_start_time",
];

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportDataRequest {
    pub format: String,
    pub output_path: String,
    pub start_time: Option<i64>,
    pub end_time: Option<i64>,
    pub selected_fields: Option<Vec<String>>,
}

#[derive(Clone, Serialize, Deserialize)]
pub enum StorageRequest {
    ExportPreferences(Option<ExportPreferences>),
    Info,
    Export(ExportDataRequest),
    Backup(PathBuf),
    PreviewRestore(String),
    Restore { hash: String, replace: bool },
    Cleanup(u16),
    Move(Option<PathBuf>),
    PreviewMove(Option<PathBuf>),
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ExportPreferences {
    pub format: Option<String>,
    pub mode: Option<String>,
    pub fields: BTreeMap<String, Vec<String>>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageInfo {
    pub install: PathBuf,
    pub install_bytes: u64,
    pub data: Option<PathBuf>,
    pub default: PathBuf,
    pub bytes: u64,
    pub pending: Option<PathBuf>,
    pub move_error: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct MovePreview {
    pub from: Option<PathBuf>,
    pub to: PathBuf,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestorePreview {
    #[serde(flatten)]
    pub preview: backup::BackupPreview,
    pub file_path: PathBuf,
}
#[derive(Clone, Serialize, Deserialize)]
pub enum StorageReply {
    Done,
    ExportPreferences(Option<ExportPreferences>),
    Info(StorageInfo),
    Move(MovePreview),
    ExportCount(u64),
    Backup(backup::BackupPreview),
    Restore(RestorePreview),
}
