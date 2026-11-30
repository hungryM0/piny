use super::common::{
    current_time_ms, load_export_classification, load_rows, ms_to_datetime_str, ms_to_local_date,
    replace_output_file, resolve_export_fields, unique_temp_path, ExportClassification, ExportRow,
    ExportTimeFilter, ExportValue,
};
use crate::domain::localization::{self, Locale};
use sqlx::{Pool, Sqlite};
use std::fmt::Write as FmtWrite;

pub async fn export_to_markdown(
    pool: &Pool<Sqlite>,
    output_path: &str,
    start_time: Option<i64>,
    end_time: Option<i64>,
    selected_fields: Option<&[String]>,
) -> Result<u64, String> {
    let fields = resolve_export_fields(selected_fields)?;
    let classification = load_export_classification(pool).await?;
    let effective_now_ms = current_time_ms();
    let filter = ExportTimeFilter {
        start_time,
        end_time,
        effective_now_ms,
    };
    let exports = load_rows(pool, filter).await?;
    let mut rows: Vec<_> = exports.iter().collect();
    rows.sort_by_key(ExportRow::start_time);

    let document = render_document(
        &rows,
        &fields,
        &classification,
        start_time,
        end_time,
        effective_now_ms,
    );
    let temp_path = unique_temp_path(output_path, "md")?;
    if let Err(error) = std::fs::write(&temp_path, document.as_bytes()) {
        let _ = std::fs::remove_file(&temp_path);
        return Err(format!("failed to write Markdown export: {error}"));
    }
    if let Err(error) = replace_output_file(&temp_path, output_path) {
        let _ = std::fs::remove_file(&temp_path);
        return Err(error);
    }
    Ok(rows.len() as u64)
}

fn render_document(
    rows: &[ExportRow<'_>],
    fields: &[&str],
    classification: &ExportClassification,
    start_time: Option<i64>,
    end_time: Option<i64>,
    exported_at: i64,
) -> String {
    let locale = Locale::from_tag(Some(classification.language()));
    let total_duration: i64 = rows.iter().filter_map(ExportRow::duration).sum();
    let range_start = start_time
        .map(ms_to_local_date)
        .unwrap_or_else(|| localization::text(locale, "native.export.rangeAll"));
    let range_end = end_time
        .map(|value| ms_to_local_date(value.saturating_sub(1)))
        .unwrap_or_else(|| localization::text(locale, "native.export.rangeCurrent"));
    let mut output = String::new();
    let title = localization::text(locale, "native.export.title");
    let _ = writeln!(output, "# {title}\n");
    let range = localization::format_text(
        locale,
        "native.export.range",
        &[("start", range_start), ("end", range_end)],
    );
    let exported = localization::format_text(
        locale,
        "native.export.exportedAt",
        &[("value", ms_to_datetime_str(exported_at))],
    );
    let records = localization::format_text(
        locale,
        "native.export.records",
        &[("count", rows.len().to_string())],
    );
    let duration = readable_duration(total_duration, locale);
    let total = localization::format_text(
        locale,
        "native.export.totalDuration",
        &[("value", duration)],
    );
    let _ = writeln!(output, "- {range}");
    let _ = writeln!(output, "- {exported}");
    let _ = writeln!(output, "- {records}");
    let _ = writeln!(output, "- {total}\n");

    if rows.is_empty() {
        let message = localization::text(locale, "native.export.empty");
        let _ = writeln!(output, "{message}");
        return output;
    }

    let mut current_date = String::new();
    for row in rows {
        let date = ms_to_local_date(row.start_time());
        if date != current_date {
            current_date = date;
            let _ = writeln!(output, "## {current_date}\n");
            let labels = fields
                .iter()
                .map(|field| escape_markdown_header(&field_label(field, locale)))
                .collect::<Vec<_>>();
            let _ = writeln!(output, "| {} |", labels.join(" | "));
            let _ = writeln!(output, "| {} |", vec!["---"; fields.len()].join(" | "));
        }
        let values = fields
            .iter()
            .map(|field| escape_markdown_cell(&field_value(field, row, classification)))
            .collect::<Vec<_>>();
        let _ = writeln!(output, "| {} |", values.join(" | "));
    }
    output
}

fn field_value(field: &str, row: &ExportRow<'_>, classification: &ExportClassification) -> String {
    match row.value(field, classification) {
        Some(ExportValue::Text(value)) if value.trim().is_empty() => "—".into(),
        Some(value) => value.into_text(!matches!(row, ExportRow::Anonymous(_))),
        None => "—".into(),
    }
}

fn escape_markdown_cell(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '\r' | '\n' => escaped.push(' '),
            '\\' | '|' | '`' | '*' | '_' | '~' | '[' | ']' | '(' | ')' | '<' | '>' | '#' | '!' => {
                escaped.push('\\');
                escaped.push(character);
            }
            _ => escaped.push(character),
        }
    }
    escaped
}

fn escape_markdown_header(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('|', "\\|")
        .replace(['\r', '\n'], " ")
}

fn readable_duration(milliseconds: i64, locale: Locale) -> String {
    let total_minutes = milliseconds.max(0) / 60_000;
    let hours = total_minutes / 60;
    let minutes = total_minutes % 60;
    localization::format_text(
        locale,
        "native.export.duration",
        &[
            ("hours", hours.to_string()),
            ("minutes", minutes.to_string()),
        ],
    )
}

fn field_label(field: &str, locale: Locale) -> String {
    localization::text(locale, &format!("native.export.field.{field}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_cells_escape_table_breakers_and_newlines() {
        assert_eq!(
            escape_markdown_cell("a|b\\c\n[next](url) #tag"),
            "a\\|b\\\\c \\[next\\]\\(url\\) \\#tag"
        );
    }

    #[test]
    fn markdown_headers_escape_column_breakers_without_changing_normal_labels() {
        assert_eq!(escape_markdown_header("Duration (ms)"), "Duration (ms)");
        assert_eq!(escape_markdown_header("A|B\nC"), "A\\|B C");
    }

    #[test]
    fn every_export_field_has_a_localized_label() {
        for field in super::super::common::ALL_EXPORT_FIELDS {
            let key = format!("native.export.field.{field}");
            assert!(
                localization::has_message(Locale::ZhCn, &key),
                "missing zh-CN {key}"
            );
            assert!(
                localization::has_message(Locale::EnUs, &key),
                "missing en-US {key}"
            );
        }
    }
}
