pub const SCHEMA_VERSION: i64 = 30;

pub const CURRENT_BASELINE_SCHEMA_SQL: &str = "
    CREATE TABLE IF NOT EXISTS sessions (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        app_name TEXT NOT NULL,
        exe_name TEXT NOT NULL,
        window_title TEXT,
        start_time INTEGER NOT NULL,
        end_time INTEGER,
        duration INTEGER,
        continuity_group_start_time INTEGER
    );

    CREATE TABLE IF NOT EXISTS session_title_samples (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        session_id INTEGER NOT NULL,
        title TEXT NOT NULL,
        start_time INTEGER NOT NULL,
        end_time INTEGER,
        FOREIGN KEY(session_id) REFERENCES sessions(id) ON DELETE CASCADE
    );

    CREATE INDEX IF NOT EXISTS idx_sessions_date ON sessions(start_time);

    CREATE UNIQUE INDEX IF NOT EXISTS idx_sessions_single_active
    ON sessions((1))
    WHERE end_time IS NULL;

    CREATE INDEX IF NOT EXISTS idx_session_title_samples_session_time
    ON session_title_samples(session_id, start_time);

    CREATE INDEX IF NOT EXISTS idx_session_title_samples_time
    ON session_title_samples(start_time, end_time);

    CREATE TABLE IF NOT EXISTS settings (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL
    );

    CREATE TABLE IF NOT EXISTS icon_cache (
        exe_name TEXT PRIMARY KEY,
        icon_base64 TEXT NOT NULL,
        last_updated INTEGER
    );
";

pub const SESSION_RANGE_INDEX_SCHEMA_SQL: &str = "
    CREATE INDEX IF NOT EXISTS idx_sessions_end_start ON sessions(end_time, start_time);
    CREATE INDEX IF NOT EXISTS idx_sessions_exe_usage_time
    ON sessions(exe_name COLLATE NOCASE, start_time, end_time);
    ANALYZE sessions;
";

pub const ACTIVITY_READ_MODELS_SCHEMA_SQL: &str = "
    CREATE TABLE IF NOT EXISTS read_model_revision (
        id INTEGER PRIMARY KEY CHECK(id = 1),
        source_revision INTEGER NOT NULL DEFAULT 0 CHECK(source_revision >= 0),
        updated_at_ms INTEGER NOT NULL DEFAULT 0 CHECK(updated_at_ms >= 0)
    );

    INSERT OR IGNORE INTO read_model_revision(id, source_revision, updated_at_ms)
    VALUES (1, 0, 0);

    CREATE TABLE IF NOT EXISTS read_model_state (
        model_name TEXT PRIMARY KEY CHECK(model_name IN ('app_catalog', 'activity_hourly')),
        schema_version INTEGER NOT NULL CHECK(schema_version > 0),
        algorithm_version INTEGER NOT NULL CHECK(algorithm_version > 0),
        timezone_fingerprint TEXT NOT NULL,
        state TEXT NOT NULL CHECK(state IN ('invalid', 'building', 'ready', 'failed')),
        coverage_start_ms INTEGER,
        coverage_end_ms INTEGER,
        backfill_cursor_ms INTEGER,
        backfill_target_revision INTEGER NOT NULL DEFAULT 0 CHECK(backfill_target_revision >= 0),
        last_success_revision INTEGER NOT NULL DEFAULT 0 CHECK(last_success_revision >= 0),
        last_error_code TEXT,
        updated_at_ms INTEGER NOT NULL DEFAULT 0 CHECK(updated_at_ms >= 0),
        CHECK(coverage_start_ms IS NULL OR coverage_end_ms IS NULL OR coverage_end_ms >= coverage_start_ms)
    );

    INSERT OR IGNORE INTO read_model_state(
        model_name, schema_version, algorithm_version, timezone_fingerprint, state
    ) VALUES
        ('app_catalog', 1, 1, 'executable-v1', 'invalid'),
        ('activity_hourly', 1, 1, 'epoch-hour-v1', 'invalid');

    CREATE TABLE IF NOT EXISTS activity_summary_dirty_ranges (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        start_ms INTEGER NOT NULL,
        end_ms INTEGER NOT NULL,
        generation INTEGER NOT NULL CHECK(generation >= 0),
        reason TEXT NOT NULL CHECK(reason IN (
            'native_insert', 'native_update', 'native_delete',
            'restore', 'rebuild'
        )),
        created_at_ms INTEGER NOT NULL DEFAULT 0 CHECK(created_at_ms >= 0),
        CHECK(end_ms > start_ms)
    );

    CREATE INDEX IF NOT EXISTS idx_activity_dirty_ranges_window
    ON activity_summary_dirty_ranges(start_ms, end_ms, generation);

    CREATE TABLE IF NOT EXISTS app_catalog_dirty_keys (
        app_key TEXT PRIMARY KEY CHECK(TRIM(app_key) <> ''),
        generation INTEGER NOT NULL CHECK(generation >= 0),
        reason TEXT NOT NULL,
        created_at_ms INTEGER NOT NULL DEFAULT 0 CHECK(created_at_ms >= 0)
    );

    CREATE INDEX IF NOT EXISTS idx_app_catalog_dirty_generation
    ON app_catalog_dirty_keys(generation, app_key);

    CREATE TABLE IF NOT EXISTS recorded_app_catalog (
        app_key TEXT PRIMARY KEY CHECK(TRIM(app_key) <> ''),
        raw_exe_name TEXT NOT NULL CHECK(TRIM(raw_exe_name) <> ''),
        display_app_name TEXT NOT NULL DEFAULT '',
        last_seen_ms INTEGER NOT NULL,
        computed_revision INTEGER NOT NULL CHECK(computed_revision >= 0),
        updated_at_ms INTEGER NOT NULL DEFAULT 0 CHECK(updated_at_ms >= 0)
    );

    CREATE INDEX IF NOT EXISTS idx_recorded_app_catalog_page
    ON recorded_app_catalog(last_seen_ms DESC, raw_exe_name ASC);

    CREATE INDEX IF NOT EXISTS idx_recorded_app_catalog_search
    ON recorded_app_catalog(raw_exe_name COLLATE NOCASE, display_app_name COLLATE NOCASE);

    CREATE TABLE IF NOT EXISTS activity_hourly_effective (
        bucket_start_ms INTEGER NOT NULL,
        bucket_end_ms INTEGER NOT NULL,
        app_key TEXT NOT NULL CHECK(TRIM(app_key) <> ''),
        raw_exe_name TEXT NOT NULL CHECK(TRIM(raw_exe_name) <> ''),
        display_app_name TEXT NOT NULL DEFAULT '',
        source_id TEXT NOT NULL,
        effective_duration_ms INTEGER NOT NULL CHECK(effective_duration_ms > 0),
        computed_revision INTEGER NOT NULL CHECK(computed_revision >= 0),
        updated_at_ms INTEGER NOT NULL DEFAULT 0 CHECK(updated_at_ms >= 0),
        PRIMARY KEY(bucket_start_ms, app_key, source_id),
        CHECK(bucket_end_ms > bucket_start_ms),
        CHECK(effective_duration_ms <= bucket_end_ms - bucket_start_ms)
    );

    CREATE INDEX IF NOT EXISTS idx_activity_hourly_range
    ON activity_hourly_effective(bucket_start_ms, bucket_end_ms);

    CREATE INDEX IF NOT EXISTS idx_activity_hourly_app_range
    ON activity_hourly_effective(app_key, bucket_start_ms, effective_duration_ms);

    DROP TRIGGER IF EXISTS trg_read_model_sessions_insert;
    CREATE TRIGGER trg_read_model_sessions_insert
    AFTER INSERT ON sessions
    WHEN TRIM(NEW.exe_name) <> ''
    BEGIN
        UPDATE read_model_revision
        SET source_revision = source_revision + 1,
            updated_at_ms = MAX(0, CAST(strftime('%s', 'now') AS INTEGER) * 1000)
        WHERE id = 1;
        INSERT INTO app_catalog_dirty_keys(app_key, generation, reason, created_at_ms)
        VALUES (
            CASE
                WHEN LOWER(TRIM(NEW.exe_name, ' \"')) LIKE '%.exe' THEN LOWER(TRIM(NEW.exe_name, ' \"'))
                ELSE LOWER(TRIM(NEW.exe_name, ' \"')) || '.exe'
            END,
            (SELECT source_revision FROM read_model_revision WHERE id = 1),
            'native_insert',
            MAX(0, CAST(strftime('%s', 'now') AS INTEGER) * 1000)
        )
        ON CONFLICT(app_key) DO UPDATE SET
            generation = excluded.generation,
            reason = excluded.reason,
            created_at_ms = excluded.created_at_ms;
        INSERT INTO activity_summary_dirty_ranges(start_ms, end_ms, generation, reason, created_at_ms)
        VALUES (
            NEW.start_time - (((NEW.start_time % 3600000) + 3600000) % 3600000),
            MAX(NEW.start_time + 1, COALESCE(NEW.end_time, NEW.start_time + 1))
              + ((3600000 - (((MAX(NEW.start_time + 1, COALESCE(NEW.end_time, NEW.start_time + 1)) % 3600000) + 3600000) % 3600000)) % 3600000),
            (SELECT source_revision FROM read_model_revision WHERE id = 1),
            'native_insert',
            MAX(0, CAST(strftime('%s', 'now') AS INTEGER) * 1000)
        );
    END;

    DROP TRIGGER IF EXISTS trg_read_model_sessions_update;
    CREATE TRIGGER trg_read_model_sessions_update
    AFTER UPDATE OF app_name, exe_name, window_title, start_time, end_time, duration ON sessions
    WHEN OLD.app_name IS NOT NEW.app_name
      OR OLD.exe_name IS NOT NEW.exe_name
      OR OLD.window_title IS NOT NEW.window_title
      OR OLD.start_time IS NOT NEW.start_time
      OR OLD.end_time IS NOT NEW.end_time
      OR OLD.duration IS NOT NEW.duration
    BEGIN
        UPDATE read_model_revision
        SET source_revision = source_revision + 1,
            updated_at_ms = MAX(0, CAST(strftime('%s', 'now') AS INTEGER) * 1000)
        WHERE id = 1;
        INSERT INTO app_catalog_dirty_keys(app_key, generation, reason, created_at_ms)
        SELECT app_key, (SELECT source_revision FROM read_model_revision WHERE id = 1),
               'native_update', MAX(0, CAST(strftime('%s', 'now') AS INTEGER) * 1000)
        FROM (
            SELECT CASE WHEN LOWER(TRIM(OLD.exe_name, ' \"')) LIKE '%.exe'
                        THEN LOWER(TRIM(OLD.exe_name, ' \"'))
                        ELSE LOWER(TRIM(OLD.exe_name, ' \"')) || '.exe' END AS app_key
            UNION
            SELECT CASE WHEN LOWER(TRIM(NEW.exe_name, ' \"')) LIKE '%.exe'
                        THEN LOWER(TRIM(NEW.exe_name, ' \"'))
                        ELSE LOWER(TRIM(NEW.exe_name, ' \"')) || '.exe' END
        ) WHERE TRIM(app_key) <> '' AND app_key <> '.exe'
        ON CONFLICT(app_key) DO UPDATE SET
            generation = excluded.generation,
            reason = excluded.reason,
            created_at_ms = excluded.created_at_ms;
        INSERT INTO activity_summary_dirty_ranges(start_ms, end_ms, generation, reason, created_at_ms)
        VALUES (
            MIN(OLD.start_time, NEW.start_time)
              - (((MIN(OLD.start_time, NEW.start_time) % 3600000) + 3600000) % 3600000),
            MAX(MAX(OLD.start_time + 1, COALESCE(OLD.end_time, OLD.start_time + 1)),
                MAX(NEW.start_time + 1, COALESCE(NEW.end_time, NEW.start_time + 1)))
              + ((3600000 - (((MAX(MAX(OLD.start_time + 1, COALESCE(OLD.end_time, OLD.start_time + 1)),
                                      MAX(NEW.start_time + 1, COALESCE(NEW.end_time, NEW.start_time + 1))) % 3600000)
                                     + 3600000) % 3600000)) % 3600000),
            (SELECT source_revision FROM read_model_revision WHERE id = 1),
            'native_update',
            MAX(0, CAST(strftime('%s', 'now') AS INTEGER) * 1000)
        );
    END;

    DROP TRIGGER IF EXISTS trg_read_model_sessions_delete;
    CREATE TRIGGER trg_read_model_sessions_delete
    AFTER DELETE ON sessions
    WHEN TRIM(OLD.exe_name) <> ''
    BEGIN
        UPDATE read_model_revision
        SET source_revision = source_revision + 1,
            updated_at_ms = MAX(0, CAST(strftime('%s', 'now') AS INTEGER) * 1000)
        WHERE id = 1;
        INSERT INTO app_catalog_dirty_keys(app_key, generation, reason, created_at_ms)
        VALUES (
            CASE WHEN LOWER(TRIM(OLD.exe_name, ' \"')) LIKE '%.exe'
                 THEN LOWER(TRIM(OLD.exe_name, ' \"'))
                 ELSE LOWER(TRIM(OLD.exe_name, ' \"')) || '.exe' END,
            (SELECT source_revision FROM read_model_revision WHERE id = 1),
            'native_delete',
            MAX(0, CAST(strftime('%s', 'now') AS INTEGER) * 1000)
        )
        ON CONFLICT(app_key) DO UPDATE SET
            generation = excluded.generation,
            reason = excluded.reason,
            created_at_ms = excluded.created_at_ms;
        INSERT INTO activity_summary_dirty_ranges(start_ms, end_ms, generation, reason, created_at_ms)
        VALUES (
            OLD.start_time - (((OLD.start_time % 3600000) + 3600000) % 3600000),
            MAX(OLD.start_time + 1, COALESCE(OLD.end_time, OLD.start_time + 1))
              + ((3600000 - (((MAX(OLD.start_time + 1, COALESCE(OLD.end_time, OLD.start_time + 1)) % 3600000) + 3600000) % 3600000)) % 3600000),
            (SELECT source_revision FROM read_model_revision WHERE id = 1),
            'native_delete',
            MAX(0, CAST(strftime('%s', 'now') AS INTEGER) * 1000)
        );
    END;

";

pub const ANONYMOUS_ACTIVITY_SCHEMA_SQL: &str = "
CREATE TABLE IF NOT EXISTS anonymous_activity (
    id TEXT PRIMARY KEY NOT NULL,
    start_time INTEGER NOT NULL,
    end_time INTEGER,
    observed_until INTEGER NOT NULL,
    CHECK (observed_until >= start_time),
    CHECK (end_time IS NULL OR end_time >= start_time)
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_anonymous_activity_active
    ON anonymous_activity((1)) WHERE end_time IS NULL;
CREATE INDEX IF NOT EXISTS idx_anonymous_activity_range
    ON anonymous_activity(COALESCE(end_time, observed_until), start_time);
CREATE TRIGGER IF NOT EXISTS trg_anonymous_read_model_insert
AFTER INSERT ON anonymous_activity
BEGIN
    UPDATE read_model_revision SET source_revision = source_revision + 1 WHERE id = 1;
    INSERT INTO activity_summary_dirty_ranges(start_ms, end_ms, generation, reason)
    VALUES (
        NEW.start_time - (((NEW.start_time % 3600000) + 3600000) % 3600000),
        MAX(NEW.start_time + 1, COALESCE(NEW.end_time, NEW.observed_until)) + ((3600000 - (((MAX(NEW.start_time + 1, COALESCE(NEW.end_time, NEW.observed_until)) % 3600000) + 3600000) % 3600000)) % 3600000),
        (SELECT source_revision FROM read_model_revision WHERE id = 1), 'native_insert'
    );
END;

CREATE TRIGGER IF NOT EXISTS trg_anonymous_read_model_update
AFTER UPDATE ON anonymous_activity
BEGIN
    UPDATE read_model_revision SET source_revision = source_revision + 1 WHERE id = 1;
    INSERT INTO activity_summary_dirty_ranges(start_ms, end_ms, generation, reason)
    SELECT
        MIN(OLD.start_time, NEW.start_time) - (((MIN(OLD.start_time, NEW.start_time) % 3600000) + 3600000) % 3600000),
        MAX(MIN(OLD.start_time, NEW.start_time) + 1, MAX(COALESCE(OLD.end_time, OLD.observed_until), COALESCE(NEW.end_time, NEW.observed_until))) + ((3600000 - (((MAX(MIN(OLD.start_time, NEW.start_time) + 1, MAX(COALESCE(OLD.end_time, OLD.observed_until), COALESCE(NEW.end_time, NEW.observed_until))) % 3600000) + 3600000) % 3600000)) % 3600000),
        (SELECT source_revision FROM read_model_revision WHERE id = 1), 'native_update'
    WHERE OLD.end_time IS NOT NULL OR NEW.end_time IS NOT NULL OR OLD.start_time != NEW.start_time;
END;

CREATE TRIGGER IF NOT EXISTS trg_anonymous_read_model_delete
AFTER DELETE ON anonymous_activity
BEGIN
    UPDATE read_model_revision SET source_revision = source_revision + 1 WHERE id = 1;
    INSERT INTO activity_summary_dirty_ranges(start_ms, end_ms, generation, reason)
    VALUES (
        OLD.start_time - (((OLD.start_time % 3600000) + 3600000) % 3600000),
        MAX(OLD.start_time + 1, COALESCE(OLD.end_time, OLD.observed_until)) + ((3600000 - (((MAX(OLD.start_time + 1, COALESCE(OLD.end_time, OLD.observed_until)) % 3600000) + 3600000) % 3600000)) % 3600000),
        (SELECT source_revision FROM read_model_revision WHERE id = 1), 'native_delete'
    );
END;
";
