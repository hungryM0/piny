//! Activity sampling and in-memory Prometheus exporter accounting.
use patina_activity_model as domain;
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
pub use engine::tracking::exporter;
