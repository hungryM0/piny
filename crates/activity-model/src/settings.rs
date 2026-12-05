use serde::{Deserialize, Serialize};

pub const DEFAULT_REMOTE_STATUS_BRIDGE_ENABLED: bool = false;
pub const DEFAULT_REMOTE_STATUS_BRIDGE_URL: &str = "";
pub const DEFAULT_REMOTE_STATUS_BRIDGE_TOKEN: &str = "";
pub const DEFAULT_REMOTE_STATUS_BRIDGE_MACHINE_ID: &str = "";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct RemoteStatusBridgeSettings {
    pub enabled: bool,
    pub url: String,
    pub token: String,
    pub machine_id: String,
}

impl Default for RemoteStatusBridgeSettings {
    fn default() -> Self {
        Self {
            enabled: DEFAULT_REMOTE_STATUS_BRIDGE_ENABLED,
            url: DEFAULT_REMOTE_STATUS_BRIDGE_URL.to_string(),
            token: DEFAULT_REMOTE_STATUS_BRIDGE_TOKEN.to_string(),
            machine_id: DEFAULT_REMOTE_STATUS_BRIDGE_MACHINE_ID.to_string(),
        }
    }
}

impl RemoteStatusBridgeSettings {
    pub fn from_storage_values(
        enabled: Option<&str>,
        url: Option<&str>,
        token: Option<&str>,
        machine_id: Option<&str>,
    ) -> Self {
        let url = url
            .unwrap_or(DEFAULT_REMOTE_STATUS_BRIDGE_URL)
            .trim()
            .to_string();
        let token = token
            .unwrap_or(DEFAULT_REMOTE_STATUS_BRIDGE_TOKEN)
            .trim()
            .to_string();
        let machine_id = machine_id
            .unwrap_or(DEFAULT_REMOTE_STATUS_BRIDGE_MACHINE_ID)
            .trim()
            .to_string();
        let enabled = enabled
            .map(|raw| parse_boolean_setting(raw, DEFAULT_REMOTE_STATUS_BRIDGE_ENABLED))
            .unwrap_or(DEFAULT_REMOTE_STATUS_BRIDGE_ENABLED)
            && !url.is_empty()
            && !token.is_empty();

        Self {
            enabled,
            url,
            token,
            machine_id,
        }
    }
}

pub fn parse_boolean_setting(raw: &str, fallback: bool) -> bool {
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => true,
        "0" | "false" | "no" | "off" => false,
        _ => fallback,
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_boolean_setting, RemoteStatusBridgeSettings};

    #[test]
    fn parse_boolean_setting_supports_common_raw_values() {
        assert!(parse_boolean_setting("1", false));
        assert!(parse_boolean_setting("YES", false));
        assert!(!parse_boolean_setting("0", true));
        assert!(!parse_boolean_setting("off", true));
        assert!(parse_boolean_setting("invalid", true));
        assert!(!parse_boolean_setting("invalid", false));
    }

    #[test]
    fn remote_status_bridge_requires_url_and_token_to_enable() {
        assert_eq!(
            RemoteStatusBridgeSettings::from_storage_values(
                Some("1"),
                Some(""),
                Some("secret"),
                Some("machine")
            ),
            RemoteStatusBridgeSettings {
                enabled: false,
                url: String::new(),
                token: "secret".to_string(),
                machine_id: "machine".to_string(),
            }
        );
        assert_eq!(
            RemoteStatusBridgeSettings::from_storage_values(
                Some("1"),
                Some("wss://worker.example/ws"),
                Some("secret"),
                Some("machine"),
            ),
            RemoteStatusBridgeSettings {
                enabled: true,
                url: "wss://worker.example/ws".to_string(),
                token: "secret".to_string(),
                machine_id: "machine".to_string(),
            }
        );
    }
}
