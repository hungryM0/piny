use crate::domain::tracking::resolve_app_override_executable;
use sqlx::{Sqlite, Transaction};
use std::collections::HashSet;

type Tx<'a> = Transaction<'a, Sqlite>;

fn app_keys(names: &[String]) -> HashSet<String> {
    names
        .iter()
        .filter_map(|name| resolve_app_override_executable(name))
        .collect()
}

pub async fn removable_apps(
    tx: &mut Tx<'_>,
    candidates: &[String],
) -> Result<Vec<String>, sqlx::Error> {
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    let candidates = app_keys(candidates);
    let cached: Vec<String> = sqlx::query_scalar("SELECT exe_name FROM icon_cache")
        .fetch_all(&mut **tx)
        .await?;
    let affected: Vec<_> = cached
        .into_iter()
        .filter_map(|name| {
            let key = resolve_app_override_executable(&name)?;
            candidates.contains(&key).then_some((name, key))
        })
        .collect();
    if affected.is_empty() {
        return Ok(Vec::new());
    }
    let references: Vec<String> = sqlx::query_scalar(
        "SELECT exe_name FROM sessions UNION SELECT exe_name FROM import_exact_sessions
         UNION SELECT exe_name FROM import_time_buckets
         UNION SELECT substr(key, length('__app_override::')+1) FROM settings WHERE key GLOB '__app_override::*'
         UNION SELECT substr(key, length('__app_link::')+1) FROM settings WHERE key GLOB '__app_link::*'
         UNION SELECT value FROM settings WHERE key GLOB '__app_link::*'",
    ).fetch_all(&mut **tx).await?;
    let referenced = app_keys(&references);
    Ok(affected
        .into_iter()
        .filter_map(|(name, key)| (!referenced.contains(&key)).then_some(name))
        .collect())
}

pub async fn removable_domains(
    tx: &mut Tx<'_>,
    candidates: &[String],
) -> Result<Vec<String>, sqlx::Error> {
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_scalar(
        "SELECT normalized_domain FROM web_favicon_cache AS icons
         WHERE normalized_domain IN (SELECT value FROM json_each(?))
           AND NOT EXISTS (SELECT 1 FROM web_activity_segments WHERE normalized_domain = icons.normalized_domain)",
    )
    .bind(serde_json::json!(candidates).to_string())
    .fetch_all(&mut **tx)
    .await
}

pub async fn prune_apps(tx: &mut Tx<'_>, candidates: &[String]) -> Result<(), sqlx::Error> {
    let keys = removable_apps(tx, candidates).await?;
    sqlx::query("DELETE FROM icon_cache WHERE exe_name IN (SELECT value FROM json_each(?))")
        .bind(serde_json::json!(keys).to_string())
        .execute(&mut **tx)
        .await?;
    Ok(())
}

pub async fn prune_domains(tx: &mut Tx<'_>, candidates: &[String]) -> Result<(), sqlx::Error> {
    let keys = removable_domains(tx, candidates).await?;
    sqlx::query(
        "DELETE FROM web_favicon_cache WHERE normalized_domain IN (SELECT value FROM json_each(?))",
    )
    .bind(serde_json::json!(keys).to_string())
    .execute(&mut **tx)
    .await?;
    Ok(())
}
