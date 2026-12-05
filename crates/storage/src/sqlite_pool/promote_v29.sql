DROP TRIGGER IF EXISTS trg_native_session_web_boundary;
DROP TRIGGER IF EXISTS trg_read_model_sessions_insert;
DROP TRIGGER IF EXISTS trg_read_model_sessions_update;
DROP TRIGGER IF EXISTS trg_read_model_sessions_delete;
DROP TRIGGER IF EXISTS trg_anonymous_read_model_insert;
DROP TRIGGER IF EXISTS trg_anonymous_read_model_update;
DROP TRIGGER IF EXISTS trg_anonymous_read_model_delete;
DROP TABLE IF EXISTS focus_history_spans;
DROP TABLE IF EXISTS focus_history_groups;
DROP TABLE IF EXISTS tool_timer_laps;
DROP TABLE IF EXISTS tool_timers;
DROP TABLE IF EXISTS tool_reminder_recurrences;
DROP TABLE IF EXISTS tool_reminder_identities;
DROP TABLE IF EXISTS tool_activity_reminder_extensions;
DROP TABLE IF EXISTS tool_activity_reminder_states;
DROP TABLE IF EXISTS tool_activity_reminder_rules;
DROP TABLE IF EXISTS tool_software_reminder_rules;
DROP TABLE IF EXISTS tool_pomodoro_tasks;
DROP TABLE IF EXISTS tool_pomodoro_task_completions;
DROP TABLE IF EXISTS tool_reminders;
DROP TABLE IF EXISTS tool_pomodoro_runs;
DROP TABLE IF EXISTS tool_daily_stats;
DROP TABLE IF EXISTS tool_free_focus;
DROP TABLE IF EXISTS web_activity_native_sessions;
DROP TABLE IF EXISTS web_activity_segments;
DROP TABLE IF EXISTS web_activity_revision;
DROP TABLE IF EXISTS web_favicon_cache;
DROP TABLE IF EXISTS import_exact_records;
DROP TABLE IF EXISTS import_exact_sessions;
DROP TABLE IF EXISTS import_time_buckets;
DROP TABLE IF EXISTS import_batches;
DROP TABLE IF EXISTS scheduled_backup_runs;
DROP TABLE IF EXISTS scheduled_backup_config;
DROP TABLE IF EXISTS scheduled_export_runs;
DROP TABLE IF EXISTS scheduled_export_config;
DROP TABLE IF EXISTS recorded_app_catalog;
DROP TABLE IF EXISTS activity_hourly_effective;
DROP TABLE IF EXISTS app_catalog_dirty_keys;
DROP TABLE IF EXISTS activity_summary_dirty_ranges;
DROP TABLE IF EXISTS read_model_state;
DROP TABLE IF EXISTS read_model_revision;
DROP TABLE IF EXISTS anonymous_activity_revision;
DROP INDEX IF EXISTS idx_sessions_app_usage_time;
DELETE FROM anonymous_activity WHERE is_web = 1;
ALTER TABLE anonymous_activity DROP COLUMN is_web;
DROP TABLE IF EXISTS _sqlx_migrations;
DELETE FROM settings WHERE key NOT IN (
    'tracking_paused', 'title_recording_enabled', 'timeline_merge_gap_secs', 'idle_timeout_secs',
    'min_session_secs', 'refresh_interval_secs', 'remote_status_bridge_enabled',
    'remote_status_bridge_url', 'remote_status_bridge_token', 'remote_status_bridge_machine_id',
    '__export_preferences', '__tracker_last_startup_self_heal_at_ms',
    '__tracker_last_startup_self_heal_summary', '__tracker_last_heartbeat_ms', '__tracker_last_successful_sample_ms'
)
AND key NOT GLOB '__app_override::*' AND key NOT GLOB '__app_link::*';
