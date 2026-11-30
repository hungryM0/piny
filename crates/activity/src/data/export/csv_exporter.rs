use super::common::{
    current_time_ms, load_export_classification, load_rows, replace_output_file,
    resolve_export_fields, sanitize_csv_text_for_excel, unique_temp_path, ExportRow,
    ExportTimeFilter, ExportValue,
};
use sqlx::{Pool, Sqlite};
use std::io::Write;

pub async fn export_to_csv(
    pool: &Pool<Sqlite>,
    output_path: &str,
    start_time: Option<i64>,
    end_time: Option<i64>,
    selected_fields: Option<&[String]>,
) -> Result<u64, String> {
    let fields = resolve_export_fields(selected_fields)?;
    let classification = load_export_classification(pool).await?;
    let filter = ExportTimeFilter {
        start_time,
        end_time,
        effective_now_ms: current_time_ms(),
    };

    let rows = load_rows(pool, filter).await?;
    let total_rows = rows.len() as u64;

    let temp_path = unique_temp_path(output_path, "csv")?;
    let write_result = (|| -> Result<(), String> {
        let mut file = std::fs::File::create(&temp_path)
            .map_err(|e| format!("failed to create output file: {e}"))?;
        file.write_all(&[0xEF, 0xBB, 0xBF])
            .map_err(|e| format!("failed to write BOM: {e}"))?;

        let mut writer = csv::Writer::from_writer(file);
        writer
            .write_record(&fields)
            .map_err(|e| format!("failed to write csv header: {e}"))?;

        for row in rows.iter() {
            let anonymous = matches!(row, ExportRow::Anonymous(_));
            let record = fields
                .iter()
                .map(|field| match row.value(field, &classification) {
                    Some(ExportValue::Text(value) | ExportValue::Label(value)) => {
                        sanitize_csv_text_for_excel(&value)
                    }
                    Some(value) => value.into_text(!anonymous),
                    None => String::new(),
                });
            writer.write_record(record).map_err(|error| {
                if anonymous {
                    format!("failed to write anonymous csv row: {error}")
                } else {
                    format!("failed to write csv row: {error}")
                }
            })?;
        }
        writer
            .flush()
            .map_err(|e| format!("failed to flush csv writer: {e}"))?;
        Ok(())
    })();

    if let Err(error) = write_result {
        let _ = std::fs::remove_file(&temp_path);
        return Err(error);
    }

    replace_output_file(&temp_path, output_path)?;
    Ok(total_rows)
}
