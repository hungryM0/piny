use crate::data::repositories::app_settings::{
    commit_app_setting_mutations_in_tx, AppSettingMutation,
};
use sqlx::SqlitePool;
use std::collections::BTreeMap;

pub use patina_activity_model::views::preferences::AppPreferences;

pub async fn load_preferences(pool: SqlitePool) -> Result<AppPreferences, String> {
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;
    let preferences = load_preferences_in_tx(&mut tx).await?;
    tx.commit().await.map_err(|e| e.to_string())?;
    Ok(preferences)
}
async fn load_preferences_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
) -> Result<AppPreferences, String> {
    let values: BTreeMap<String, String> = sqlx::query_as::<_, (String, String)>(
        "SELECT key,value FROM settings WHERE key IN (
         'timeline_merge_gap_secs','idle_timeout_secs','min_session_secs','refresh_interval_secs',
         'tracking_paused','title_recording_enabled',
         'remote_status_bridge_enabled','remote_status_bridge_url','remote_status_bridge_token','remote_status_bridge_machine_id')",
    )
    .fetch_all(&mut **tx)
    .await
    .map_err(|e| e.to_string())?
    .into_iter()
    .collect();
    let value = |key: &str| values.get(key).map(String::as_str);
    let integer_setting = |key: &str, default| {
        value(key)
            .and_then(|text| text.parse().ok())
            .unwrap_or(default)
    };
    Ok(AppPreferences {
        remote: crate::RemoteStatusBridgeSettings::from_storage_values(
            value("remote_status_bridge_enabled"),
            value("remote_status_bridge_url"),
            value("remote_status_bridge_token"),
            value("remote_status_bridge_machine_id"),
        ),
        timeline_merge_gap_secs: ((integer_setting("timeline_merge_gap_secs", 180).clamp(60, 300)
            + 30)
            / 60)
            * 60,
        idle_timeout_secs: ((integer_setting("idle_timeout_secs", 900).clamp(300, 1800) + 30) / 60)
            * 60,
        min_session_secs: ((integer_setting("min_session_secs", 300).clamp(0, 600) + 30) / 60) * 60,
        refresh_interval_secs: match integer_setting("refresh_interval_secs", 2) {
            v @ (1 | 3) => v,
            _ => 2,
        },
        paused: values
            .get("tracking_paused")
            .is_some_and(|s| crate::domain::settings::parse_boolean_setting(s, false)),
        titles: values
            .get("title_recording_enabled")
            .is_none_or(|s| crate::domain::settings::parse_boolean_setting(s, true)),
    })
}
pub(super) async fn save_preferences(
    pool: SqlitePool,
    original: &AppPreferences,
    edited: &AppPreferences,
) -> Result<AppPreferences, crate::ActivityError> {
    if !edited.valid() {
        return Err("invalid settings".into());
    }
    let integer_fields = |preferences: &AppPreferences| {
        [
            (
                "timeline_merge_gap_secs",
                preferences.timeline_merge_gap_secs,
            ),
            ("idle_timeout_secs", preferences.idle_timeout_secs),
            ("min_session_secs", preferences.min_session_secs),
            ("refresh_interval_secs", preferences.refresh_interval_secs),
            ("tracking_paused", i64::from(preferences.paused)),
            ("title_recording_enabled", i64::from(preferences.titles)),
            (
                "remote_status_bridge_enabled",
                i64::from(preferences.remote.enabled),
            ),
        ]
    };
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;
    let stored = load_preferences_in_tx(&mut tx).await?;
    let mut changes = Vec::new();
    for (((key, value), (_, was)), (_, current)) in integer_fields(edited)
        .into_iter()
        .zip(integer_fields(original))
        .zip(integer_fields(&stored))
    {
        if value == was {
            continue;
        }
        if current != was {
            return Err(crate::ActivityError::Conflict(
                "setting changed since loading".into(),
            ));
        }
        changes.push(AppSettingMutation {
            key: key.into(),
            value: value.to_string(),
        });
    }
    for (key, from, to, current) in [
        (
            "remote_status_bridge_url",
            original.remote.url.as_str(),
            edited.remote.url.as_str(),
            stored.remote.url.as_str(),
        ),
        (
            "remote_status_bridge_token",
            original.remote.token.as_str(),
            edited.remote.token.as_str(),
            stored.remote.token.as_str(),
        ),
    ] {
        if from != to {
            if current != from {
                return Err(crate::ActivityError::Conflict(
                    "setting changed since loading".into(),
                ));
            }
            changes.push(AppSettingMutation {
                key: key.into(),
                value: to.into(),
            });
        }
    }
    commit_app_setting_mutations_in_tx(&mut tx, &changes)
        .await
        .map_err(|e| e.to_string())?;
    let now = crate::platform::clock::unix_timestamp_millis_i64();
    if original.titles != edited.titles && !edited.titles {
        crate::data::repositories::sessions::disable_active_title_tx(&mut tx, now)
            .await
            .map_err(|e| e.to_string())?;
    }
    let committed = load_preferences_in_tx(&mut tx).await?;
    tx.commit().await.map_err(|e| e.to_string())?;
    Ok(committed)
}

use super::{
    desktop::{RecordingSignals, TrackingHost},
    services::ActivityBridges,
};
use std::sync::Arc;

struct LivePreferences {
    signals: RecordingSignals,
    bridges: Arc<ActivityBridges>,
}

pub struct Preferences {
    pool: SqlitePool,
    live: Option<LivePreferences>,
}

impl Preferences {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool, live: None }
    }
    pub fn with_recording(
        pool: SqlitePool,
        signals: RecordingSignals,
        bridges: Arc<ActivityBridges>,
    ) -> Self {
        Self {
            pool,
            live: Some(LivePreferences { signals, bridges }),
        }
    }
    pub async fn preferences(&self) -> Result<AppPreferences, crate::ActivityError> {
        Ok(load_preferences(self.pool.clone()).await?)
    }
    pub async fn save_preferences(
        &self,
        old: AppPreferences,
        next: AppPreferences,
    ) -> Result<(), crate::ActivityError> {
        let _guard = match &self.live {
            Some(live) => Some(live.signals.projection().transition.lock().await),
            None => None,
        };
        let committed = save_preferences(self.pool.clone(), &old, &next).await?;
        if let Some(live) = &self.live {
            let host = &live.signals;
            if old.paused != next.paused {
                host.pause().set_after_write(
                    next.paused,
                    crate::platform::clock::unix_timestamp_millis_i64(),
                );
            }
            if old.titles != next.titles {
                host.titles().set_enabled(next.titles);
            }
            if old.remote != next.remote {
                live.bridges.apply(&committed);
            }
            host.projection().note_tracking_policy_change();
            host.notify();
        }
        Ok(())
    }
}
