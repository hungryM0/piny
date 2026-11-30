use super::common::{
    current_time_ms, field_type, load_export_classification, load_sessions, load_web_activity,
    replace_output_file, resolve_export_fields, unique_temp_path, ExportClassification,
    ExportFieldType, ExportRow, ExportTimeFilter, ExportValue,
};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::{Pool, SqlSafeStr, Sqlite};
use std::{future::Future, path::Path};

struct ResolvedFields {
    session_cols: Vec<&'static str>,
    web_cols: Vec<&'static str>,
}

pub async fn export_to_sqlite(
    pool: &Pool<Sqlite>,
    output_path: &str,
    start_time: Option<i64>,
    end_time: Option<i64>,
    selected_fields: Option<&[String]>,
) -> Result<u64, String> {
    let resolved = resolve_sqlite_fields(selected_fields)?;
    let classification = load_export_classification(pool).await?;
    let temp_path = unique_temp_path(output_path, "sqlite")?;
    let _ = std::fs::remove_file(&temp_path);

    let dst = open_output_db(&temp_path).await?;
    let filter = ExportTimeFilter {
        start_time,
        end_time,
        effective_now_ms: current_time_ms(),
    };

    let copy_result = async {
        let session_count = copy_rows(
            &dst,
            "sessions",
            ("sessions", "session"),
            &resolved.session_cols,
            load_sessions(pool, filter),
            |row| ExportRow::Session(row),
            &classification,
        )
        .await?;
        let web_count = copy_rows(
            &dst,
            "web_activity_segments",
            ("web", "web activity"),
            &resolved.web_cols,
            load_web_activity(pool, filter),
            |row| ExportRow::Web(row),
            &classification,
        )
        .await?;
        let anonymous_count =
            copy_anonymous(pool, &dst, filter, selected_fields, &classification).await?;
        Ok::<u64, String>((session_count + web_count + anonymous_count) as u64)
    }
    .await;
    dst.close().await;

    let row_count = match copy_result {
        Ok(row_count) => row_count,
        Err(error) => {
            let _ = std::fs::remove_file(&temp_path);
            return Err(error);
        }
    };

    replace_output_file(&temp_path, output_path)?;
    Ok(row_count)
}

async fn copy_anonymous(
    pool: &Pool<Sqlite>,
    dst: &Pool<Sqlite>,
    filter: ExportTimeFilter,
    selected_fields: Option<&[String]>,
    classification: &ExportClassification,
) -> Result<usize, String> {
    let fields = resolve_export_fields(selected_fields)?;
    let rows = super::common::load_anonymous_activity(pool, filter).await?;
    let mut tx = dst.begin().await.map_err(|error| error.to_string())?;
    create_table(&mut tx, "anonymous_activity", &fields, true)
        .await
        .map_err(|error| error.to_string())?;
    let insert = build_insert_query("anonymous_activity", &fields);
    for row in &rows {
        let mut query = sqlx::query(insert.clone());
        for field in &fields {
            query = query.bind(super::common::anonymous_field_value(
                field,
                row,
                classification,
            ));
        }
        query
            .execute(&mut *tx)
            .await
            .map_err(|error| error.to_string())?;
    }
    tx.commit().await.map_err(|error| error.to_string())?;
    Ok(rows.len())
}

fn resolve_sqlite_fields(selected_fields: Option<&[String]>) -> Result<ResolvedFields, String> {
    let fields = resolve_export_fields(selected_fields)?;
    let mut session_cols = Vec::new();
    let mut web_cols = Vec::new();

    for field in fields {
        match field {
            "app_name"
            | "exe_name"
            | "window_title"
            | "session_id"
            | "continuity_group_start_time" => session_cols.push(field),
            "domain" | "normalized_domain" | "url" | "page_title" | "web_segment_id"
            | "browser_client_id" | "browser_kind" | "browser_exe_name" | "favicon_url"
            | "web_source" | "created_at" | "updated_at" => web_cols.push(field),
            _ => {
                session_cols.push(field);
                web_cols.push(field);
            }
        }
    }

    Ok(ResolvedFields {
        session_cols,
        web_cols,
    })
}

pub(crate) fn resolved_sqlite_column_names(
    selected_fields: &[String],
) -> Result<(Vec<String>, Vec<String>), String> {
    let resolved = resolve_sqlite_fields(Some(selected_fields))?;
    Ok((
        resolved
            .session_cols
            .iter()
            .map(|column| column.to_string())
            .collect(),
        resolved
            .web_cols
            .iter()
            .map(|column| column.to_string())
            .collect(),
    ))
}

async fn open_output_db(path: &Path) -> Result<Pool<Sqlite>, String> {
    let options = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true);

    SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .map_err(|e| format!("failed to create output database: {e}"))
}

async fn copy_rows<T>(
    dst: &Pool<Sqlite>,
    table: &'static str,
    (commit_label, row_label): (&str, &str),
    columns: &[&str],
    read: impl Future<Output = Result<Vec<T>, sqlx::Error>>,
    project: impl for<'a> Fn(&'a T) -> ExportRow<'a>,
    classification: &ExportClassification,
) -> Result<usize, String> {
    let mut tx = dst
        .begin()
        .await
        .map_err(|error| format!("begin sqlite export transaction: {error}"))?;
    create_table(&mut tx, table, columns, false)
        .await
        .map_err(|error| format!("create {table}: {error}"))?;
    let count = if columns.is_empty() {
        0
    } else {
        let rows = read
            .await
            .map_err(|error| format!("query failed: {error}"))?;
        let insert = build_insert_query(table, columns);
        for source in &rows {
            let row = project(source);
            let mut query = sqlx::query(insert.clone());
            for field in columns {
                query = match row.value(field, classification) {
                    Some(ExportValue::Integer(value)) => query.bind(value),
                    Some(ExportValue::Minutes(value)) => query.bind(value as f64 / 60_000.0),
                    Some(value) => query.bind(value.into_text(false)),
                    None => query.bind(None::<String>),
                };
            }
            query
                .execute(&mut *tx)
                .await
                .map_err(|error| format!("insert {row_label}: {error}"))?;
        }
        rows.len()
    };
    tx.commit()
        .await
        .map_err(|error| format!("commit {commit_label} export: {error}"))?;
    Ok(count)
}

async fn create_table(
    tx: &mut sqlx::Transaction<'_, Sqlite>,
    table: &str,
    columns: &[&str],
    all_nullable: bool,
) -> Result<(), sqlx::Error> {
    let mut definitions = vec!["id INTEGER PRIMARY KEY AUTOINCREMENT".to_owned()];
    definitions.extend(columns.iter().map(|column| {
        let kind = match field_type(column) {
            ExportFieldType::Text => "TEXT",
            ExportFieldType::Integer => "INTEGER",
            ExportFieldType::Minutes => "REAL",
        };
        let nullable = all_nullable
            || matches!(
                *column,
                "end_time"
                    | "duration_ms"
                    | "duration_minutes"
                    | "window_title"
                    | "url"
                    | "page_title"
                    | "favicon_url"
            );
        let constraint = if nullable { "" } else { " NOT NULL" };
        format!("{column} {kind}{constraint}")
    }));
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "CREATE TABLE {table} ({})",
        definitions.join(", ")
    )))
    .execute(&mut **tx)
    .await?;
    Ok(())
}

fn build_insert_query(table: &'static str, columns: &[&str]) -> sqlx::SqlStr {
    let placeholders = vec!["?"; columns.len()];
    sqlx::AssertSqlSafe(format!(
        "INSERT INTO {table} ({}) VALUES ({})",
        columns.join(", "),
        placeholders.join(", ")
    ))
    .into_sql_str()
}
