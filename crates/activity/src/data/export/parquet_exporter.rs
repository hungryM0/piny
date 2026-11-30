use super::common::{
    current_time_ms, field_type, load_export_classification, load_rows, replace_output_file,
    resolve_export_fields, unique_temp_path, ExportClassification, ExportFieldType, ExportRows,
    ExportTimeFilter, ExportValue,
};
use arrow::array::{Float64Array, Int64Array, StringArray};
use arrow::datatypes::{DataType, Field, Schema};
use arrow::record_batch::RecordBatch;
use parquet::arrow::ArrowWriter;
use parquet::file::properties::WriterProperties;
use sqlx::{Pool, Sqlite};
use std::sync::Arc;

pub async fn export_to_parquet(
    pool: &Pool<Sqlite>,
    output_path: &str,
    selected_fields: Option<&[String]>,
    start_time: Option<i64>,
    end_time: Option<i64>,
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
    let batch = build_record_batch(&rows, parquet_schema(&fields), &classification)?;

    let temp_path = unique_temp_path(output_path, "parquet")?;
    let write_result = (|| -> Result<(), String> {
        let file = std::fs::File::create(&temp_path)
            .map_err(|e| format!("failed to create output file: {e}"))?;
        let props = WriterProperties::builder().build();
        let mut writer = ArrowWriter::try_new(file, batch.schema(), Some(props))
            .map_err(|e| format!("failed to create parquet writer: {e}"))?;
        writer
            .write(&batch)
            .map_err(|e| format!("failed to write parquet: {e}"))?;
        writer
            .close()
            .map_err(|e| format!("failed to close parquet writer: {e}"))?;
        Ok(())
    })();

    if let Err(error) = write_result {
        let _ = std::fs::remove_file(&temp_path);
        return Err(error);
    }

    replace_output_file(&temp_path, output_path)?;
    Ok(total_rows)
}

fn field_data_type(name: &str) -> DataType {
    match field_type(name) {
        ExportFieldType::Integer => DataType::Int64,
        ExportFieldType::Minutes => DataType::Float64,
        ExportFieldType::Text => DataType::Utf8,
    }
}

fn field_is_always_not_null(name: &str) -> bool {
    matches!(
        name,
        "record_type"
            | "category"
            | "category_id"
            | "category_color"
            | "start_time"
            | "local_date"
            | "local_week"
            | "local_month"
            | "weekday"
            | "start_hour"
            | "source_key"
            | "source_name"
    )
}

pub(crate) fn resolved_parquet_schema(selected_fields: &[String]) -> Result<Schema, String> {
    Ok(parquet_schema(&resolve_export_fields(Some(
        selected_fields,
    ))?))
}

fn parquet_schema(fields: &[&str]) -> Schema {
    Schema::new(
        fields
            .iter()
            .map(|&name| Field::new(name, field_data_type(name), !field_is_always_not_null(name)))
            .collect::<Vec<_>>(),
    )
}

fn build_record_batch(
    rows: &ExportRows,
    schema: Schema,
    classification: &ExportClassification,
) -> Result<RecordBatch, String> {
    let mut columns: Vec<Arc<dyn arrow::array::Array>> = Vec::with_capacity(schema.fields().len());
    for field in schema.fields() {
        let values = rows
            .iter()
            .map(|row| row.value(field.name(), classification));
        let array: Arc<dyn arrow::array::Array> = match field.data_type() {
            DataType::Utf8 => Arc::new(StringArray::from(
                values
                    .map(|value| value.map(|cell| cell.into_text(false)))
                    .collect::<Vec<_>>(),
            )),
            DataType::Int64 => Arc::new(Int64Array::from_iter(values.map(|value| {
                value.map(|cell| match cell {
                    ExportValue::Integer(value) => value,
                    _ => unreachable!("expected an integer export field"),
                })
            }))),
            DataType::Float64 => Arc::new(Float64Array::from_iter(values.map(|value| {
                value.map(|cell| match cell {
                    ExportValue::Minutes(value) => value as f64 / 60_000.0,
                    _ => unreachable!("expected an export duration"),
                })
            }))),
            _ => unreachable!("export field data type should be supported"),
        };
        columns.push(array);
    }
    RecordBatch::try_new(Arc::new(schema), columns)
        .map_err(|e| format!("failed to create record batch: {e}"))
}
