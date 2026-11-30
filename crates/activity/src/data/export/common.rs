use crate::data::repositories::classification_settings::load_classification_snapshot;
use crate::domain::classification::ClassificationSnapshot;
use chrono::{DateTime, Datelike, Timelike};
use sqlx::{Pool, Sqlite};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub use patina_activity_model::views::storage::{ALL_EXPORT_FIELDS, DEFAULT_EXPORT_FIELDS};

pub fn resolve_export_fields(
    selected_fields: Option<&[String]>,
) -> Result<Vec<&'static str>, String> {
    let Some(selected_fields) = selected_fields else {
        return Ok(DEFAULT_EXPORT_FIELDS.to_vec());
    };

    if selected_fields.is_empty() {
        return Err("select at least one export field".to_string());
    }

    let allowed: HashSet<&str> = ALL_EXPORT_FIELDS.iter().copied().collect();
    let mut seen = HashSet::new();
    let mut ordered = Vec::new();

    for field in selected_fields {
        if !allowed.contains(field.as_str()) {
            return Err(format!("unknown export field: {field}"));
        }

        if seen.insert(field.as_str()) {
            ordered.push(
                ALL_EXPORT_FIELDS
                    .iter()
                    .find(|candidate| **candidate == field.as_str())
                    .copied()
                    .expect("validated export field should exist"),
            );
        }
    }

    Ok(ordered)
}

pub fn paths_refer_to_same_file(left: &Path, right: &Path) -> bool {
    fn normalized(path: &Path) -> Option<PathBuf> {
        if let Ok(canonical) = std::fs::canonicalize(path) {
            return Some(canonical);
        }
        let file_name = path.file_name()?;
        let parent = path
            .parent()
            .filter(|value| !value.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        std::fs::canonicalize(parent)
            .ok()
            .map(|value| value.join(file_name))
    }

    let (Some(left), Some(right)) = (normalized(left), normalized(right)) else {
        return false;
    };
    #[cfg(windows)]
    {
        left.to_string_lossy()
            .eq_ignore_ascii_case(&right.to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        left == right
    }
}

pub type ExportClassification = ClassificationSnapshot;

pub type AnonymousExportRow =
    crate::data::repositories::anonymous_activity::AnonymousActivityRecord;

pub async fn load_anonymous_activity(
    pool: &Pool<Sqlite>,
    filter: ExportTimeFilter,
) -> Result<Vec<AnonymousExportRow>, String> {
    let mut rows = crate::data::repositories::anonymous_activity::read_range(
        pool,
        filter.start_time.unwrap_or(i64::MIN),
        filter.end_time.unwrap_or(i64::MAX),
    )
    .await
    .map_err(|error| format!("failed to read anonymous export activity: {error}"))?;
    for row in &mut rows {
        row.end_time = Some(
            row.end_time
                .unwrap_or(row.observed_until)
                .min(filter.effective_now_ms)
                .max(row.start_time),
        );
    }
    Ok(rows)
}

pub fn anonymous_field_value(
    field: &str,
    row: &AnonymousExportRow,
    classification: &ExportClassification,
) -> Option<String> {
    anonymous_value(field, row, classification).map(|value| value.into_text(false))
}

fn anonymous_value(
    field: &str,
    row: &AnonymousExportRow,
    classification: &ExportClassification,
) -> Option<ExportValue> {
    use ExportValue::{Integer, Minutes, Plain};

    let end = row.end_time.unwrap_or(row.observed_until);
    let duration = (end - row.start_time).max(0);
    Some(match field {
        "record_type" => Plain(
            if row.is_web {
                "anonymous_web"
            } else {
                "anonymous"
            }
            .into(),
        ),
        "category_id" | "source_key" => Plain("anonymous".into()),
        "category" | "source_name" => Plain(crate::domain::localization::text(
            crate::domain::localization::Locale::from_tag(Some(classification.language())),
            "native.export.anonymousActivity",
        )),
        "category_color" => Plain("#8F98A8".into()),
        "start_time" => Plain(ms_to_datetime_str(row.start_time)),
        "end_time" => Plain(ms_to_datetime_str(end)),
        "duration_ms" => Integer(duration),
        "duration_minutes" => Minutes(duration),
        "local_date" => Plain(ms_to_local_date(row.start_time)),
        "local_week" => Plain(ms_to_local_week(row.start_time)),
        "local_month" => Plain(ms_to_local_month(row.start_time)),
        "weekday" => Integer(ms_to_local_weekday(row.start_time)),
        "start_hour" => Integer(ms_to_local_hour(row.start_time)),
        _ => return None,
    })
}

pub async fn load_export_classification(
    pool: &Pool<Sqlite>,
) -> Result<ExportClassification, String> {
    load_classification_snapshot(pool).await
}

pub fn validate_time_range(start_time: Option<i64>, end_time: Option<i64>) -> Result<(), String> {
    if let (Some(start_time), Some(end_time)) = (start_time, end_time) {
        if start_time >= end_time {
            return Err("export start time must be before end time".to_string());
        }
    }

    Ok(())
}

#[derive(Clone, Copy, Debug)]
pub struct ExportTimeFilter {
    pub start_time: Option<i64>,
    pub end_time: Option<i64>,
    pub effective_now_ms: i64,
}

pub fn build_overlap_where_clause(filter: ExportTimeFilter) -> (String, Vec<i64>) {
    match (filter.start_time, filter.end_time) {
        (Some(start_time), Some(end_time)) => (
            "WHERE start_time < ? AND COALESCE(end_time, ?) > ?".to_string(),
            vec![end_time, filter.effective_now_ms, start_time],
        ),
        (Some(start_time), None) => (
            "WHERE COALESCE(end_time, ?) > ?".to_string(),
            vec![filter.effective_now_ms, start_time],
        ),
        (None, Some(end_time)) => ("WHERE start_time < ?".to_string(), vec![end_time]),
        (None, None) => (String::new(), Vec::new()),
    }
}

pub fn current_time_ms() -> i64 {
    crate::platform::clock::unix_timestamp_millis_i64()
}

pub fn ms_to_datetime_str(ms: i64) -> String {
    let secs = ms / 1000;
    let millis = ms.rem_euclid(1000);
    let nanos = (millis * 1_000_000) as u32;
    let odt = DateTime::from_timestamp(secs, nanos)
        .unwrap_or_default()
        .with_timezone(&chrono::Local);
    odt.format("%Y-%m-%d %H:%M:%S").to_string()
}

pub fn ms_to_local_date(ms: i64) -> String {
    let datetime = local_datetime(ms);
    format!(
        "{:04}-{:02}-{:02}",
        datetime.year(),
        datetime.month(),
        datetime.day()
    )
}

pub fn ms_to_local_week(ms: i64) -> String {
    let iso_week = local_datetime(ms).iso_week();
    format!("{}-W{:02}", iso_week.year(), iso_week.week())
}

pub fn ms_to_local_month(ms: i64) -> String {
    let datetime = local_datetime(ms);
    format!("{:04}-{:02}", datetime.year(), datetime.month())
}

pub fn ms_to_local_weekday(ms: i64) -> i64 {
    i64::from(local_datetime(ms).weekday().number_from_monday())
}

pub fn ms_to_local_hour(ms: i64) -> i64 {
    i64::from(local_datetime(ms).hour())
}

fn local_datetime(ms: i64) -> DateTime<chrono::Local> {
    let secs = ms / 1000;
    let millis = ms.rem_euclid(1000);
    let nanos = (millis * 1_000_000) as u32;
    DateTime::from_timestamp(secs, nanos)
        .unwrap_or_default()
        .with_timezone(&chrono::Local)
}

pub fn sanitize_csv_text_for_excel(value: &str) -> String {
    let first_non_whitespace = value.chars().find(|ch| !ch.is_whitespace());
    if matches!(
        first_non_whitespace,
        Some('=') | Some('+') | Some('-') | Some('@')
    ) {
        format!("'{value}")
    } else {
        value.to_string()
    }
}

pub fn unique_temp_path(output_path: &str, extension: &str) -> Result<PathBuf, String> {
    let output = Path::new(output_path);
    let directory = output.parent().unwrap_or_else(|| Path::new("."));
    let file_name = output
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| "output path must include a file name".to_string())?;
    let extension = extension.trim_start_matches('.');
    let suffix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();

    Ok(directory.join(format!(
        ".{file_name}.tmp-{}-{suffix}.{extension}",
        std::process::id()
    )))
}

pub fn replace_output_file(temp_path: &Path, output_path: &str) -> Result<(), String> {
    let output_path = Path::new(output_path);
    if output_path.exists() {
        std::fs::remove_file(output_path)
            .map_err(|e| format!("failed to replace existing output file: {e}"))?;
    }

    std::fs::rename(temp_path, output_path)
        .map_err(|e| format!("failed to move export into place: {e}"))
}

#[derive(sqlx::FromRow)]
pub(super) struct SessionRow {
    id: i64,
    app_name: String,
    exe_name: String,
    window_title: Option<String>,
    start_time: i64,
    end_time: Option<i64>,
    duration: Option<i64>,
    continuity_group_start_time: i64,
}

#[derive(sqlx::FromRow)]
pub(super) struct WebRow {
    id: i64,
    browser_client_id: String,
    browser_kind: String,
    browser_exe_name: String,
    domain: String,
    normalized_domain: String,
    url: Option<String>,
    title: Option<String>,
    favicon_url: Option<String>,
    start_time: i64,
    end_time: Option<i64>,
    duration: Option<i64>,
    source: String,
    created_at: i64,
    updated_at: i64,
}

pub(super) enum ExportRow<'a> {
    Session(&'a SessionRow),
    Web(&'a WebRow),
    Anonymous(&'a AnonymousExportRow),
}

pub(super) enum ExportFieldType {
    Text,
    Integer,
    Minutes,
}

pub(super) fn field_type(name: &str) -> ExportFieldType {
    match name {
        "duration_ms" | "weekday" | "start_hour" | "session_id" | "web_segment_id" => {
            ExportFieldType::Integer
        }
        "duration_minutes" => ExportFieldType::Minutes,
        _ => ExportFieldType::Text,
    }
}

pub(super) enum ExportValue {
    Text(String),
    Label(String),
    Plain(String),
    Integer(i64),
    Minutes(i64),
}

impl ExportValue {
    pub(super) fn into_text(self, round_minutes: bool) -> String {
        match self {
            Self::Text(value) | Self::Label(value) | Self::Plain(value) => value,
            Self::Integer(value) => value.to_string(),
            Self::Minutes(value) if round_minutes => format!("{:.3}", value as f64 / 60_000.0),
            Self::Minutes(value) => (value as f64 / 60_000.0).to_string(),
        }
    }
}

impl ExportRow<'_> {
    fn timing(&self) -> (i64, Option<i64>, Option<i64>) {
        match self {
            Self::Session(row) => (row.start_time, row.end_time, row.duration),
            Self::Web(row) => (row.start_time, row.end_time, row.duration),
            Self::Anonymous(row) => (
                row.start_time,
                row.end_time,
                Some(row.end_time.unwrap_or(row.observed_until) - row.start_time),
            ),
        }
    }

    pub(super) fn start_time(&self) -> i64 {
        self.timing().0
    }

    pub(super) fn duration(&self) -> Option<i64> {
        self.timing().2
    }

    pub(super) fn value(
        &self,
        field: &str,
        classification: &ExportClassification,
    ) -> Option<ExportValue> {
        use ExportValue::{Integer, Label, Minutes, Plain, Text};

        if let Self::Anonymous(row) = self {
            return anonymous_value(field, row, classification);
        }
        let (start, end, duration) = self.timing();
        Some(match field {
            "category" | "category_id" | "category_color" => {
                let category = match self {
                    Self::Session(row) => classification.resolve_session_category(&row.exe_name),
                    Self::Web(row) => classification.resolve_web_category(&row.normalized_domain),
                    Self::Anonymous(_) => unreachable!(),
                };
                Label(match field {
                    "category_id" => category.id,
                    "category_color" => category.color,
                    _ => category.label,
                })
            }
            "start_time" => Plain(ms_to_datetime_str(start)),
            "end_time" => Plain(ms_to_datetime_str(end?)),
            "duration_ms" => Integer(duration?),
            "duration_minutes" => Minutes(duration?),
            "local_date" => Plain(ms_to_local_date(start)),
            "local_week" => Plain(ms_to_local_week(start)),
            "local_month" => Plain(ms_to_local_month(start)),
            "weekday" => Integer(ms_to_local_weekday(start)),
            "start_hour" => Integer(ms_to_local_hour(start)),
            _ => match self {
                Self::Session(row) => match field {
                    "record_type" => Plain("session".into()),
                    "session_id" => Integer(row.id),
                    "app_name" | "source_name" => Text(row.app_name.clone()),
                    "exe_name" => Text(row.exe_name.clone()),
                    "window_title" => Text(row.window_title.clone()?),
                    "continuity_group_start_time" => {
                        Plain(ms_to_datetime_str(row.continuity_group_start_time))
                    }
                    "source_key" => Text(row.exe_name.to_ascii_lowercase()),
                    _ => return None,
                },
                Self::Web(row) => match field {
                    "record_type" => Plain("web".into()),
                    "web_segment_id" => Integer(row.id),
                    "domain" | "source_name" => Text(row.domain.clone()),
                    "normalized_domain" => Text(row.normalized_domain.clone()),
                    "url" => Text(row.url.clone()?),
                    "page_title" => Text(row.title.clone()?),
                    "browser_client_id" => Text(row.browser_client_id.clone()),
                    "browser_kind" => Text(row.browser_kind.clone()),
                    "browser_exe_name" => Text(row.browser_exe_name.clone()),
                    "favicon_url" => Text(row.favicon_url.clone()?),
                    "web_source" => Text(row.source.clone()),
                    "created_at" => Plain(ms_to_datetime_str(row.created_at)),
                    "updated_at" => Plain(ms_to_datetime_str(row.updated_at)),
                    "source_key" => Text(row.normalized_domain.to_ascii_lowercase()),
                    _ => return None,
                },
                Self::Anonymous(_) => unreachable!(),
            },
        })
    }
}

pub(super) struct ExportRows {
    sessions: Vec<SessionRow>,
    web: Vec<WebRow>,
    anonymous: Vec<AnonymousExportRow>,
}

impl ExportRows {
    pub(super) fn len(&self) -> usize {
        self.sessions.len() + self.web.len() + self.anonymous.len()
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = ExportRow<'_>> {
        self.sessions
            .iter()
            .map(ExportRow::Session)
            .chain(self.web.iter().map(ExportRow::Web))
            .chain(self.anonymous.iter().map(ExportRow::Anonymous))
    }
}

pub(super) async fn load_rows(
    pool: &Pool<Sqlite>,
    filter: ExportTimeFilter,
) -> Result<ExportRows, String> {
    Ok(ExportRows {
        sessions: load_sessions(pool, filter)
            .await
            .map_err(|error| format!("failed to read sessions: {error}"))?,
        web: load_web_activity(pool, filter)
            .await
            .map_err(|error| format!("failed to read web activity: {error}"))?,
        anonymous: load_anonymous_activity(pool, filter).await?,
    })
}

pub(super) async fn load_sessions(
    pool: &Pool<Sqlite>,
    filter: ExportTimeFilter,
) -> Result<Vec<SessionRow>, sqlx::Error> {
    let (clause, params) = build_overlap_where_clause(filter);
    let sql = format!(
        "SELECT id, app_name, exe_name, window_title, start_time, end_time, duration,
                COALESCE(continuity_group_start_time, start_time) AS continuity_group_start_time
         FROM sessions {} ORDER BY id ASC",
        clause
    );
    let mut query = sqlx::query_as(sqlx::AssertSqlSafe(sql));
    for param in params {
        query = query.bind(param);
    }
    query.fetch_all(pool).await
}

pub(super) async fn load_web_activity(
    pool: &Pool<Sqlite>,
    filter: ExportTimeFilter,
) -> Result<Vec<WebRow>, sqlx::Error> {
    let (clause, params) = build_overlap_where_clause(filter);
    let sql = format!(
        "SELECT id, browser_client_id, browser_kind, browser_exe_name, domain,
                normalized_domain, url, title, favicon_url, start_time, end_time,
                duration, source, created_at, updated_at
         FROM web_activity_segments {} ORDER BY id ASC",
        clause
    );
    let mut query = sqlx::query_as(sqlx::AssertSqlSafe(sql));
    for param in params {
        query = query.bind(param);
    }
    query.fetch_all(pool).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_user_field_selection_is_rejected() {
        let fields: Vec<String> = Vec::new();
        assert!(resolve_export_fields(Some(&fields)).is_err());
        assert_eq!(
            resolve_export_fields(None).unwrap(),
            DEFAULT_EXPORT_FIELDS.to_vec()
        );
    }

    #[test]
    fn duplicate_export_fields_are_deduped_in_user_order() {
        let fields = vec![
            "url".to_string(),
            "url".to_string(),
            "record_type".to_string(),
        ];
        assert_eq!(
            resolve_export_fields(Some(&fields)).unwrap(),
            vec!["url", "record_type"]
        );
    }

    #[test]
    fn output_path_guard_recognizes_the_same_existing_file() {
        let path =
            std::env::temp_dir().join(format!("patina-export-source-{}.db", std::process::id()));
        std::fs::write(&path, b"source").unwrap();
        assert!(paths_refer_to_same_file(&path, &path));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn overlap_clause_matches_existing_read_model_shape() {
        let filter = ExportTimeFilter {
            start_time: Some(100),
            end_time: Some(200),
            effective_now_ms: 180,
        };

        assert_eq!(
            build_overlap_where_clause(filter),
            (
                "WHERE start_time < ? AND COALESCE(end_time, ?) > ?".to_string(),
                vec![200, 180, 100]
            )
        );
    }

    #[test]
    fn csv_excel_formula_prefixes_are_escaped_after_whitespace() {
        assert_eq!(sanitize_csv_text_for_excel("=1+1"), "'=1+1");
        assert_eq!(sanitize_csv_text_for_excel("  @cmd"), "'  @cmd");
        assert_eq!(sanitize_csv_text_for_excel("plain"), "plain");
    }

    #[test]
    fn invalid_time_range_is_rejected() {
        assert!(validate_time_range(Some(10), Some(10)).is_err());
        assert!(validate_time_range(Some(10), Some(11)).is_ok());
    }
}
