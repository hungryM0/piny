use super::common::{
    current_time_ms, load_rows, ms_to_datetime_str, ms_to_local_date, replace_output_file,
    resolve_export_fields, unique_temp_path, ExportRow, ExportTimeFilter, ExportValue,
};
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
    let effective_now_ms = current_time_ms();
    let filter = ExportTimeFilter {
        start_time,
        end_time,
        effective_now_ms,
    };
    let exports = load_rows(pool, filter).await?;
    let mut rows: Vec<_> = exports.iter().collect();
    rows.sort_by_key(ExportRow::start_time);

    let document = render_document(&rows, &fields, start_time, end_time, effective_now_ms);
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
    start_time: Option<i64>,
    end_time: Option<i64>,
    exported_at: i64,
) -> String {
    let total_duration: i64 = rows.iter().filter_map(ExportRow::duration).sum();
    let range_start = start_time
        .map(ms_to_local_date)
        .unwrap_or_else(|| "全部".into());
    let range_end = end_time
        .map(|value| ms_to_local_date(value.saturating_sub(1)))
        .unwrap_or_else(|| "当前".into());
    let exported_at = ms_to_datetime_str(exported_at);
    let records = rows.len();
    let duration = readable_duration(total_duration);
    let mut output = format!(
        "# Patina 活动记录\n\n- 导出范围：{range_start} 至 {range_end}\n- 导出时间：{exported_at}\n- 记录数量：{records}\n- 总时长：{duration}\n\n"
    );

    if rows.is_empty() {
        output.push_str("所选范围内没有活动记录。\n");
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
                .map(|field| escape_markdown_header(field_label(field)))
                .collect::<Vec<_>>();
            let _ = writeln!(output, "| {} |", labels.join(" | "));
            let _ = writeln!(output, "| {} |", vec!["---"; fields.len()].join(" | "));
        }
        let values = fields
            .iter()
            .map(|field| escape_markdown_cell(&field_value(field, row)))
            .collect::<Vec<_>>();
        let _ = writeln!(output, "| {} |", values.join(" | "));
    }
    output
}

fn field_value(field: &str, row: &ExportRow<'_>) -> String {
    match row.value(field) {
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

fn readable_duration(milliseconds: i64) -> String {
    let total_minutes = milliseconds.max(0) / 60_000;
    let hours = total_minutes / 60;
    let minutes = total_minutes % 60;
    format!("{hours} 小时 {minutes} 分钟")
}

fn field_label(field: &str) -> &'static str {
    match field {
        "app_name" => "应用名称",
        "continuity_group_start_time" => "连续组开始时间",
        "duration_minutes" => "时长（分钟）",
        "duration_ms" => "时长（毫秒）",
        "end_time" => "结束时间",
        "exe_name" => "可执行文件名",
        "local_date" => "本地日期",
        "local_month" => "本地月份",
        "local_week" => "本地周",
        "record_type" => "记录类型",
        "session_id" => "会话 ID",
        "source_key" => "来源键",
        "source_name" => "来源名称",
        "start_hour" => "开始小时",
        "start_time" => "开始时间",
        "weekday" => "星期",
        "window_title" => "窗口标题",
        _ => unreachable!("validated export field: {field}"),
    }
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
    fn every_export_field_has_a_chinese_label() {
        for field in super::super::common::ALL_EXPORT_FIELDS {
            assert!(!field_label(field).is_ascii(), "missing Chinese {field}");
        }
    }
}
