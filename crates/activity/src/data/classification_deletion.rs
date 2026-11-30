use crate::data::repositories::{
    app_links::APP_LINK_PREFIX, classification_settings::APP_OVERRIDE_KEY_PREFIX,
    icon_cache::acquire_icon_cache_maintenance,
};
use crate::domain::tracking::resolve_app_override_executable;
use sqlx::{Sqlite, SqlitePool, Transaction};
use std::collections::BTreeSet;

pub use patina_activity_model::views::deletion::{Impact, Target};

type Tx<'a> = Transaction<'a, Sqlite>;
fn app_matches(raw: &str, key: &str) -> bool {
    resolve_app_override_executable(raw).as_deref() == Some(key)
}

async fn app_impact(tx: &mut Tx<'_>, key: &str) -> Result<Impact, String> {
    let key = resolve_app_override_executable(key).ok_or("empty application identity")?;
    let mut members = BTreeSet::from([key.clone()]);
    let executables: Vec<String> = sqlx::query_scalar(
        "SELECT exe_name FROM sessions UNION SELECT exe_name FROM import_exact_sessions
         UNION SELECT exe_name FROM import_time_buckets",
    )
    .fetch_all(&mut **tx)
    .await
    .map_err(|e| e.to_string())?;
    members.extend(executables.into_iter().filter(|exe| app_matches(exe, &key)));
    let keys:Vec<String>=sqlx::query_scalar("SELECT exe_name FROM icon_cache UNION SELECT substr(key,length('__app_override::')+1) FROM settings WHERE key GLOB '__app_override::*'").fetch_all(&mut **tx).await.map_err(|e|e.to_string())?;
    members.extend(keys.into_iter().filter(|exe| app_matches(exe, &key)));
    let pairs:Vec<(String,String)>=sqlx::query_as("SELECT substr(key,length('__app_link::')+1),value FROM settings WHERE key GLOB '__app_link::*'").fetch_all(&mut **tx).await.map_err(|e|e.to_string())?;
    let links = pairs
        .into_iter()
        .filter(|(member, parent)| app_matches(member, &key) || app_matches(parent, &key))
        .collect();
    Ok(Impact {
        target: Target::App(key),
        members,
        links,
    })
}

async fn delete_apps(tx: &mut Tx<'_>, plan: &Impact) -> Result<(), sqlx::Error> {
    let keys = serde_json::json!(plan.members).to_string();
    for query in [
        "DELETE FROM session_title_samples WHERE session_id IN (SELECT id FROM sessions WHERE exe_name IN (SELECT value FROM json_each(?)))",
        "DELETE FROM sessions WHERE exe_name IN (SELECT value FROM json_each(?))",
        "DELETE FROM import_exact_sessions WHERE exe_name IN (SELECT value FROM json_each(?))",
        "DELETE FROM import_time_buckets WHERE exe_name IN (SELECT value FROM json_each(?))",
        "DELETE FROM icon_cache WHERE exe_name IN (SELECT value FROM json_each(?))",
     ] {
        sqlx::query(query).bind(&keys).execute(&mut **tx).await?;
    }
    sqlx::query("DELETE FROM settings WHERE key IN (SELECT ? || value FROM json_each(?))")
        .bind(APP_OVERRIDE_KEY_PREFIX)
        .bind(keys)
        .execute(&mut **tx)
        .await?;
    for (member, _) in &plan.links {
        sqlx::query("DELETE FROM settings WHERE key=?")
            .bind(format!("{APP_LINK_PREFIX}{member}"))
            .execute(&mut **tx)
            .await?;
    }
    let Target::App(key) = &plan.target;
    {
        for query in [
            "DELETE FROM recorded_app_catalog WHERE app_key=?",
            "DELETE FROM activity_hourly_effective WHERE app_key=?",
            "DELETE FROM app_catalog_dirty_keys WHERE app_key=?",
        ] {
            sqlx::query(query).bind(key).execute(&mut **tx).await?;
        }
    }
    Ok(())
}

pub async fn run(
    pool: &SqlitePool,
    target: &Target,
    confirmed: Option<Impact>,
) -> Result<Impact, crate::ActivityError> {
    let _guard = if confirmed.is_some() {
        Some(acquire_icon_cache_maintenance(pool).await)
    } else {
        None
    };
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;
    let Target::App(key) = target;
    let plan = app_impact(&mut tx, key).await?;
    if let Some(expected) = confirmed {
        if expected != plan {
            return Err(crate::ActivityError::Conflict(
                "deletion scope changed; preview again".into(),
            ));
        }
        delete_apps(&mut tx, &plan)
            .await
            .map_err(|e| e.to_string())?;
        super::user_data_maintenance::refresh_import_batch_counts(&mut tx)
            .await
            .map_err(|e| e.to_string())?;
    }
    tx.commit().await.map_err(|e| e.to_string())?;
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::Executor;

    async fn database() -> SqlitePool {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        crate::data::sqlite_pool::prepare_pool_schema(&pool, std::path::Path::new(":memory:"))
            .await
            .unwrap();
        pool
    }

    #[tokio::test]
    async fn selected_application_only_and_recheck_before_erasing() {
        let pool = database().await;
        pool.execute("INSERT INTO sessions(app_name,exe_name,start_time,end_time,duration) VALUES ('Editor','root.exe',0,10,10),('Editor','child.exe',10,20,10);
            INSERT INTO icon_cache(exe_name,icon_base64,last_updated) VALUES ('ROOT.EXE','i',1),('child.exe','i',1);
            INSERT INTO settings(key,value) VALUES ('__app_link::child.exe','root.exe'),('__app_override::root.exe','{}'),('__app_override::child.exe','{}')").await.unwrap();
        let target = Target::App("root.exe".into());
        pool.execute("INSERT INTO recorded_app_catalog(app_key,raw_exe_name,display_app_name,last_seen_ms,has_native_records,has_import_exact_records,has_import_bucket_records,computed_revision) VALUES ('root.exe','ROOT.EXE','Editor',10,1,0,0,1);
            INSERT INTO activity_hourly_effective(bucket_start_ms,bucket_end_ms,app_key,raw_exe_name,display_app_name,origin,source_id,effective_duration_ms,computed_revision) VALUES (0,3600000,'root.exe','ROOT.EXE','Editor','native','1',10,1)").await.unwrap();
        let stale = run(&pool, &target, None).await.unwrap();
        assert_eq!(stale.links.len(), 1);
        pool.execute(
            "INSERT INTO settings(key,value) VALUES ('__app_link::second.exe','root.exe')",
        )
        .await
        .unwrap();
        assert!(run(&pool, &target, Some(stale)).await.is_err());
        let plan = run(&pool, &target, None).await.unwrap();
        pool.execute("CREATE TRIGGER refuse_icon BEFORE DELETE ON icon_cache BEGIN SELECT RAISE(ABORT,'fixture'); END").await.unwrap();
        assert!(run(&pool, &target, Some(plan.clone())).await.is_err());
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM sessions")
                .fetch_one(&pool)
                .await
                .unwrap(),
            2
        );
        pool.execute("DROP TRIGGER refuse_icon").await.unwrap();
        run(&pool, &target, Some(plan)).await.unwrap();
        for query in [
            "SELECT count(*) FROM recorded_app_catalog WHERE app_key='root.exe'",
            "SELECT count(*) FROM activity_hourly_effective WHERE app_key='root.exe'",
            "SELECT count(*) FROM app_catalog_dirty_keys WHERE app_key='root.exe'",
        ] {
            assert_eq!(
                sqlx::query_scalar::<_, i64>(query)
                    .fetch_one(&pool)
                    .await
                    .unwrap(),
                0
            );
        }
        for (query, expected) in [
            (
                "SELECT count(*) FROM sessions WHERE exe_name='child.exe'",
                1,
            ),
            ("SELECT count(*) FROM sessions WHERE exe_name='root.exe'", 0),
            ("SELECT count(*) FROM icon_cache", 1),
            (
                "SELECT count(*) FROM settings WHERE key GLOB '__app_link::*'",
                0,
            ),
            (
                "SELECT count(*) FROM settings WHERE key='__app_override::root.exe'",
                0,
            ),
        ] {
            assert_eq!(
                sqlx::query_scalar::<_, i64>(query)
                    .fetch_one(&pool)
                    .await
                    .unwrap(),
                expected
            );
        }
    }
}
