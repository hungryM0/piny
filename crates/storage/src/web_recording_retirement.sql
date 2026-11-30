UPDATE scheduled_export_config
SET selected_fields_json = (
    SELECT CASE WHEN count(*) = 0 THEN '["record_type","category","start_time","end_time","duration_ms","app_name","exe_name","window_title"]'
        ELSE json_group_array(value ORDER BY key) END
    FROM json_each(scheduled_export_config.selected_fields_json)
    WHERE type <> 'text' OR value NOT IN ('domain', 'normalized_domain', 'url', 'page_title', 'web_segment_id',
        'browser_client_id', 'browser_kind', 'browser_exe_name', 'favicon_url', 'web_source', 'created_at', 'updated_at')
)
WHERE json_valid(selected_fields_json) AND json_type(selected_fields_json) = 'array' AND EXISTS (
    SELECT 1 FROM json_each(selected_fields_json)
    WHERE value IN ('domain', 'normalized_domain', 'url', 'page_title', 'web_segment_id',
        'browser_client_id', 'browser_kind', 'browser_exe_name', 'favicon_url', 'web_source', 'created_at', 'updated_at')
);

UPDATE scheduled_export_runs
SET selected_fields_json = (
    SELECT CASE WHEN count(*) = 0 THEN '["record_type","category","start_time","end_time","duration_ms","app_name","exe_name","window_title"]'
        ELSE json_group_array(value ORDER BY key) END
    FROM json_each(scheduled_export_runs.selected_fields_json)
    WHERE type <> 'text' OR value NOT IN ('domain', 'normalized_domain', 'url', 'page_title', 'web_segment_id',
        'browser_client_id', 'browser_kind', 'browser_exe_name', 'favicon_url', 'web_source', 'created_at', 'updated_at')
),
phase = 'claimed', file_state = 'absent', row_count = NULL, size_bytes = NULL, sha256 = NULL
WHERE phase IN ('claimed', 'written') AND status IN ('running', 'retry_wait')
  AND json_valid(selected_fields_json) AND json_type(selected_fields_json) = 'array'
  AND json_array_length(selected_fields_json) > 0;
