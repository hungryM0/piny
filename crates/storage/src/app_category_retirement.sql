DELETE FROM settings
WHERE key GLOB '__category_label_override::*'
   OR key GLOB '__category_color_override::*'
   OR key GLOB '__category_default_color_assignment::*'
   OR key GLOB '__custom_category::*'
   OR key GLOB '__deleted_category::*'
   OR key GLOB '__classification_manual_confirmation_migration::*'
   OR key IN ('hourly_activity_chart_mode', '__ui_history_modes', '__ui_data_kind',
       '__gpui_history_modes', '__gpui_data_kind');

DELETE FROM settings
WHERE key GLOB '__app_override::*'
  AND CASE WHEN json_valid(value) THEN json_type(value) = 'object'
      AND json_type(value, '$.category') IS NOT NULL
      AND NOT EXISTS (
          SELECT 1 FROM json_each(settings.value)
          WHERE key NOT IN ('category', 'updatedAt')
            AND NOT (key IN ('enabled', 'track', 'captureTitle') AND type = 'true')
      ) ELSE 0 END;

UPDATE settings
SET value = json_remove(value, '$.category')
WHERE key GLOB '__app_override::*'
  AND CASE WHEN json_valid(value) THEN json_type(value) = 'object'
      AND json_type(value, '$.category') IS NOT NULL ELSE 0 END;

UPDATE settings
SET value = json_set(value, '$.fields', json((
    SELECT json_group_object(format.key, json((
        SELECT json_group_array(value ORDER BY key)
        FROM json_each(format.value)
        WHERE type <> 'text' OR value NOT IN ('category', 'category_id', 'category_color')
    )))
    FROM json_each(settings.value, '$.fields') AS format
)))
WHERE key = '__export_preferences'
  AND CASE WHEN json_valid(value) THEN json_type(value, '$.fields') = 'object'
      AND NOT EXISTS (SELECT 1 FROM json_each(settings.value, '$.fields') WHERE type <> 'array')
      ELSE 0 END;

UPDATE scheduled_export_config
SET selected_fields_json = (
    SELECT CASE WHEN count(*) = 0 THEN '["record_type","start_time","end_time","duration_ms","app_name","exe_name","window_title"]'
        ELSE json_group_array(value ORDER BY key) END
    FROM json_each(scheduled_export_config.selected_fields_json)
    WHERE type <> 'text' OR value NOT IN ('category', 'category_id', 'category_color')
)
WHERE CASE WHEN json_valid(selected_fields_json) THEN json_type(selected_fields_json) = 'array'
    AND EXISTS (
        SELECT 1 FROM json_each(selected_fields_json)
        WHERE value IN ('category', 'category_id', 'category_color')
    ) ELSE 0 END;

UPDATE scheduled_export_runs
SET selected_fields_json = (
    SELECT CASE WHEN count(*) = 0 THEN '["record_type","start_time","end_time","duration_ms","app_name","exe_name","window_title"]'
        ELSE json_group_array(value ORDER BY key) END
    FROM json_each(scheduled_export_runs.selected_fields_json)
    WHERE type <> 'text' OR value NOT IN ('category', 'category_id', 'category_color')
),
phase = 'claimed', file_state = 'absent', row_count = NULL, size_bytes = NULL, sha256 = NULL
WHERE phase IN ('claimed', 'written') AND status IN ('running', 'retry_wait')
  AND CASE WHEN json_valid(selected_fields_json) THEN json_type(selected_fields_json) = 'array'
      AND EXISTS (
          SELECT 1 FROM json_each(selected_fields_json)
          WHERE value IN ('category', 'category_id', 'category_color')
      ) ELSE 0 END;

ALTER TABLE import_exact_sessions DROP COLUMN source_category;
ALTER TABLE import_time_buckets DROP COLUMN source_category;
