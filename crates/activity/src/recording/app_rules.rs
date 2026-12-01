use crate::data::repositories::app_rule_settings::{
    apply_app_rule_mutations_in_tx, load_app_settings_snapshot_in_tx, AppRuleMutation,
};
pub use patina_activity_model::views::app_management::{AppLinkEdit, AppRule, AppRules};
use sqlx::SqlitePool;
use std::collections::BTreeMap;

pub(super) async fn load_app_rules(pool: SqlitePool) -> Result<AppRules, String> {
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;
    let app_management = load_app_settings_snapshot_in_tx(&mut tx).await?;
    let titles_enabled: Option<String> =
        sqlx::query_scalar("SELECT value FROM settings WHERE key='title_recording_enabled'")
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
    let titles_enabled = titles_enabled
        .as_deref()
        .is_none_or(|v| crate::domain::settings::parse_boolean_setting(v, true));
    let identities:Vec<(String,String)>=sqlx::query_as("SELECT exe_name,MAX(app_name) FROM (SELECT exe_name,app_name FROM sessions UNION ALL SELECT exe_name,app_name FROM import_exact_sessions UNION ALL SELECT exe_name,app_name FROM import_time_buckets UNION ALL SELECT substr(key,17),'' FROM settings WHERE key GLOB '__app_override::*') GROUP BY exe_name ORDER BY exe_name").fetch_all(&mut *tx).await.map_err(|e|e.to_string())?;
    let overrides: BTreeMap<String, String> = sqlx::query_as::<_, (String, String)>(
        "SELECT substr(key,17),value FROM settings WHERE key GLOB '__app_override::*'",
    )
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| e.to_string())?
    .into_iter()
    .collect();
    let app_links: BTreeMap<String, String> = sqlx::query_as::<_, (String, String)>(
        "SELECT substr(key,13),value FROM settings WHERE key GLOB '__app_link::*'",
    )
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| e.to_string())?
    .into_iter()
    .collect();
    tx.commit().await.map_err(|e| e.to_string())?;
    let mut names_by_exe = BTreeMap::<String, String>::new();
    for (exe, name) in identities {
        let exe = crate::domain::app_management::canonical_exe(&exe);
        if exe.is_empty() || exe == "activity:anonymous" {
            continue;
        }
        let fallback = names_by_exe.entry(exe).or_default();
        if name > *fallback {
            *fallback = name;
        }
    }
    for identity in app_links.keys().chain(app_links.values()) {
        names_by_exe.entry(identity.clone()).or_default();
    }
    let mut apps = Vec::with_capacity(names_by_exe.len());
    for (exe, fallback) in names_by_exe {
        let original = overrides.get(&exe).cloned();
        let raw: serde_json::Value =
            serde_json::from_str(original.as_deref().unwrap_or("{}")).map_err(|e| e.to_string())?;
        let (name, color) = app_management.app_appearance(&exe);
        apps.push(AppRule {
            name: name
                .unwrap_or(if fallback.is_empty() {
                    exe.trim_end_matches(".exe")
                } else {
                    &fallback
                })
                .to_owned(),
            color: color.unwrap_or("").into(),
            track: app_management.is_app_enabled(&exe),
            titles: raw["captureTitle"].as_bool().unwrap_or(true),
            exe,
            original,
        });
    }
    Ok(AppRules {
        titles_enabled,
        apps,
        app_links,
    })
}
pub(super) async fn save_app_rules(
    pool: &SqlitePool,
    apps: &[AppRule],
    links: &[AppLinkEdit],
) -> Result<(), crate::ActivityError> {
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;
    let mut mutations = Vec::new();
    for link in links {
        mutations.push(AppRuleMutation {
            key: format!("__app_link::{}", link.member),
            value: Some(
                serde_json::json!({"parent":link.parent,"previous":link.original}).to_string(),
            ),
        });
    }
    for app in apps {
        if app.exe.is_empty()
            || app.exe == "activity:anonymous"
            || app.name.trim().encode_utf16().count() > 80
        {
            return Err("invalid application change".into());
        }
        if !app.color.is_empty()
            && !(app.color.len() == 7
                && app.color.starts_with('#')
                && app.color[1..].bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err("invalid color".into());
        }
        let key = format!("__app_override::{}", app.exe);
        let old: Option<String> = sqlx::query_scalar("SELECT value FROM settings WHERE key=?")
            .bind(&key)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
        if old != app.original {
            return Err(crate::ActivityError::Conflict(
                "application changed since loading".into(),
            ));
        }
        let mut raw: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(old.as_deref().unwrap_or("{}")).map_err(|e| e.to_string())?;
        for (field, v) in [("displayName", app.name.trim()), ("color", &app.color)] {
            if v.is_empty() {
                raw.remove(field);
            } else {
                raw.insert(field.into(), v.into());
            }
        }
        for (field, value) in [("track", app.track), ("captureTitle", app.titles)] {
            if value {
                raw.remove(field);
            } else {
                raw.insert(field.into(), false.into());
            }
        }
        raw.insert(
            "updatedAt".into(),
            crate::platform::clock::unix_timestamp_millis_i64().into(),
        );
        mutations.push(AppRuleMutation {
            key,
            value: Some(serde_json::Value::Object(raw).to_string()),
        });
    }
    apply_app_rule_mutations_in_tx(&mut tx, &mutations).await?;
    let now = crate::platform::clock::unix_timestamp_millis_i64();
    for rule in apps {
        if !rule.track {
            crate::data::repositories::sessions::end_active_session_for_exe_tx(
                &mut tx, &rule.exe, now,
            )
            .await
            .map_err(|e| e.to_string())?;
        }
        if !rule.titles {
            crate::data::repositories::sessions::disable_active_title_for_exe_tx(
                &mut tx, &rule.exe, now,
            )
            .await
            .map_err(|e| e.to_string())?;
        }
    }
    Ok(tx.commit().await.map_err(|e| e.to_string())?)
}
