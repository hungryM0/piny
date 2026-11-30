use super::desktop::{RecordingSignals, TrackingHost};
use crate::{
    data::repositories::icon_cache,
    engine::{
        remote_status_bridge::{
            generate_machine_id, RemoteStatusBridgeStore, RemoteStatusStoreFuture,
        },
        tracking::runtime_snapshot::TrackingRuntimeSnapshot,
    },
    AppPreferences,
};
use sqlx::SqlitePool;
use std::sync::Arc;

pub struct ActivityBridges {
    remote: crate::engine::remote_status_bridge::RemoteStatusBridgeRuntimeState,
    host: RecordingSignals,
    pool: SqlitePool,
}

impl ActivityBridges {
    pub fn new(pool: SqlitePool, host: RecordingSignals) -> Self {
        let remote = crate::engine::remote_status_bridge::RemoteStatusBridgeRuntimeState::new(
            host.snapshot_changes(),
        );
        Self { pool, remote, host }
    }

    pub fn apply(self: &Arc<Self>, prefs: &AppPreferences) {
        self.remote.update(self.clone(), prefs.remote.clone());
    }

    pub(super) fn stop(self: &Arc<Self>) {
        self.remote.update(self.clone(), Default::default());
    }
}

pub async fn ensure_machine_id(pool: &SqlitePool) -> Result<(), String> {
    sqlx::query(
        "INSERT INTO settings(key,value) VALUES('remote_status_bridge_machine_id',?)
        ON CONFLICT(key) DO UPDATE SET value=excluded.value WHERE trim(settings.value)=''",
    )
    .bind(generate_machine_id())
    .execute(pool)
    .await
    .map_err(|e| e.to_string())?;
    Ok(())
}

impl RemoteStatusBridgeStore for ActivityBridges {
    fn snapshot(&self) -> Option<TrackingRuntimeSnapshot> {
        self.host.projection().snapshot()
    }
    fn load_icon<'a>(&'a self, exe: &'a str) -> RemoteStatusStoreFuture<'a, Option<String>> {
        Box::pin(icon_cache::fetch_icon_for_exe(&self.pool, exe))
    }
}
