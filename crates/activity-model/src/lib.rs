//! Pure activity rules and types shared between sampling, persistence and presentation.
pub mod activity_read_model;
pub mod app_management;
pub mod backup;
pub mod color;
pub mod icon_color;
pub mod settings;
pub mod tracking;
pub mod views;

pub use color::{
    app_color as default_app_color, icon_color, icon_color_from_bgra, icon_png, icon_png_from_bgra,
};
pub use settings::RemoteStatusBridgeSettings;
pub use views::{
    analysis::{Series, Trends},
    app_management::{AppLinkEdit, AppRule, AppRules},
    deletion::Impact as DeletionImpact,
    history::{HistoryDay, HistoryRecord},
    preferences::AppPreferences,
    storage::{ExportDataRequest, StorageRequest, ALL_EXPORT_FIELDS, DEFAULT_EXPORT_FIELDS},
    today::{AppEdit, AppUsage, DaySummary},
    tracking::CurrentActivity,
};
