use serde::{Deserialize, Serialize};
#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct AppPreferences {
    pub remote: crate::settings::RemoteStatusBridgeSettings,
    #[serde(rename = "gap")]
    pub timeline_merge_gap_secs: i64,
    #[serde(rename = "idle")]
    pub idle_timeout_secs: i64,
    #[serde(rename = "minimum")]
    pub min_session_secs: i64,
    #[serde(rename = "refresh")]
    pub refresh_interval_secs: i64,
    pub paused: bool,
    pub titles: bool,
}
impl AppPreferences {
    pub fn remote_endpoint_valid(&self) -> bool {
        url::Url::parse(&self.remote.url).is_ok_and(|u| {
            matches!(u.scheme(), "ws" | "wss") && u.host().is_some() && u.fragment().is_none()
        })
    }
    pub fn valid(&self) -> bool {
        (!self.remote.enabled
            || (!self.remote.token.trim().is_empty() && self.remote_endpoint_valid()))
            && (60..=300).contains(&self.timeline_merge_gap_secs)
            && self.timeline_merge_gap_secs % 60 == 0
            && (300..=1800).contains(&self.idle_timeout_secs)
            && self.idle_timeout_secs % 60 == 0
            && (0..=600).contains(&self.min_session_secs)
            && self.min_session_secs % 60 == 0
            && (1..=3).contains(&self.refresh_interval_secs)
    }
}
