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
        "SELECT exe_name FROM sessions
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

pub async fn prune_apps(tx: &mut Tx<'_>, candidates: &[String]) -> Result<(), sqlx::Error> {
    let keys = removable_apps(tx, candidates).await?;
    sqlx::query("DELETE FROM icon_cache WHERE exe_name IN (SELECT value FROM json_each(?))")
        .bind(serde_json::json!(keys).to_string())
        .execute(&mut **tx)
        .await?;
    Ok(())
}
