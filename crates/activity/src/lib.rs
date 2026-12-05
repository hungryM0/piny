//! Activity recording, native probes and local data services.
#[allow(
    dead_code,
    reason = "shared repositories also serve the main desktop views"
)]
mod data;
use patina_activity_model as domain;
mod recording;
use recording::{analysis, desktop, history, today};
#[allow(
    dead_code,
    reason = "shared engine diagnostics are available to diagnostics"
)]
mod engine;
#[allow(
    dead_code,
    reason = "shared native probes include full application diagnostics"
)]
mod platform;
pub use data::app_deletion::Impact as DeletionImpact;

pub use domain::settings::RemoteStatusBridgeSettings;

pub use color::app_color as default_app_color;
pub use color::icon_color;
pub use color::icon_png;
pub use color::icon_png_from_bgra;
pub use data::export::common::{ALL_EXPORT_FIELDS, DEFAULT_EXPORT_FIELDS};
pub use data::export::write::ExportDataRequest;
pub use desktop::{open_database, CurrentActivity, Recorder, RecordingControl, RecordingSignals};
use patina_activity_model::color;
pub use recording::services::{ensure_machine_id, ActivityBridges};
pub use recording::storage::{prepare_database_for_startup, StorageOperations, StorageRequest};
pub use recording::{
    app_management::AppManagement, error::ActivityError, maintenance::ActivityMaintenance,
    preferences::Preferences, queries::ActivityQueries,
};

pub use today::{AppEdit, AppUsage, DaySummary};

pub use history::{HistoryDay, HistoryRecord};

pub use analysis::{Series, Trends};

pub use recording::app_rules::{AppLinkEdit, AppRule, AppRules};
pub use recording::preferences::{load_preferences as load_app_preferences, AppPreferences};

#[cfg(debug_assertions)]
#[path = "data/tracking_runtime/native_icon_acceptance.rs"]
mod native_icon_acceptance;

#[cfg(debug_assertions)]
pub fn verify_native_probe_lifecycle(executable: &std::path::Path) -> Result<(), String> {
    platform::windows::native_probe::acceptance::verify(executable)?;
    native_icon_acceptance::verify(executable);
    Ok(())
}
