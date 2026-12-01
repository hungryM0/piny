use serde_json::Value;
use std::collections::HashMap;

pub const APP_OVERRIDE_KEY_PREFIX: &str = "__app_override::";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct AppOverride {
    enabled: bool,
    display_name: Option<String>,
    color: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct AppSettingsSnapshot {
    app_link_owners: HashMap<String, String>,
    app_overrides: HashMap<String, AppOverride>,
}

impl AppSettingsSnapshot {
    pub fn from_settings(rows: impl IntoIterator<Item = (String, String)>) -> Self {
        let mut snapshot = Self::default();
        for (key, value) in rows {
            if let Some(member) = key.strip_prefix("__app_link::") {
                // A chosen parent can itself be a helper with a different inferred owner.
                snapshot
                    .app_link_owners
                    .entry(value.clone())
                    .or_insert_with(|| value.clone());
                snapshot.app_link_owners.insert(member.to_string(), value);
                continue;
            }
            if let Some(raw_exe) = key.strip_prefix(APP_OVERRIDE_KEY_PREFIX) {
                if let Some(value) = parse_override(&value) {
                    snapshot.app_overrides.insert(canonical_exe(raw_exe), value);
                }
                continue;
            }
        }
        snapshot
    }

    pub fn is_app_enabled(&self, exe_name: &str) -> bool {
        self.app_overrides
            .get(&canonical_exe(exe_name))
            .map(|value| value.enabled)
            .unwrap_or(true)
    }

    fn linked_app_owner(&self, exe: &str, inferred: &str) -> Option<&str> {
        self.app_link_owners
            .get(exe)
            .or_else(|| self.app_link_owners.get(inferred))
            .or_else(|| self.app_link_owners.get(inferred.trim_end_matches(".exe")))
            .map(String::as_str)
    }

    pub fn app_owner(&self, exe: &str) -> String {
        let observed = canonical_exe(exe);
        let inferred = crate::tracking::resolve_app_override_executable(exe).unwrap_or_default();
        self.linked_app_owner(&observed, &inferred)
            .map(str::to_owned)
            .unwrap_or(inferred)
    }

    pub fn app_appearance(&self, owner: &str) -> (Option<&str>, Option<&str>) {
        let value = self.app_overrides.get(owner);
        (
            value.and_then(|v| v.display_name.as_deref()),
            value.and_then(|v| v.color.as_deref()),
        )
    }
}

pub fn canonical_exe(value: &str) -> String {
    value.trim().trim_matches('"').to_ascii_lowercase()
}

fn parse_override(raw_value: &str) -> Option<AppOverride> {
    let parsed = serde_json::from_str::<Value>(raw_value).ok()?;
    let enabled = parsed
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(true)
        && parsed.get("track").and_then(Value::as_bool).unwrap_or(true);
    Some(AppOverride {
        enabled,
        display_name: parsed
            .get("displayName")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        color: parsed
            .get("color")
            .and_then(Value::as_str)
            .and_then(normalize_hex_color),
    })
}

fn normalize_hex_color(value: &str) -> Option<String> {
    let raw = value.trim();
    if raw.is_empty() {
        return None;
    }
    let normalized = if raw.starts_with('#') {
        raw.to_string()
    } else {
        format!("#{raw}")
    };
    (normalized.len() == 7 && normalized.chars().skip(1).all(|ch| ch.is_ascii_hexdigit()))
        .then(|| normalized.to_ascii_uppercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(rows: &[(&str, &str)]) -> AppSettingsSnapshot {
        AppSettingsSnapshot::from_settings(
            rows.iter()
                .map(|(key, value)| (key.to_string(), value.to_string())),
        )
    }

    #[test]
    fn explicit_helper_links_take_precedence_over_inferred_executables() {
        let app_management = snapshot(&[
            ("__app_link::douyin_tray.exe", "studio.exe"),
            ("__app_link::editor.exe", "douyin_widget.exe"),
            ("__app_link::douyin.exe", "player.exe"),
        ]);
        for (exe, owner) in [
            ("Douyin_Tray.EXE", "studio.exe"),
            ("editor.exe", "douyin_widget.exe"),
            ("douyin_widget.exe", "douyin_widget.exe"),
            ("douyin_helper.exe", "player.exe"),
        ] {
            assert_eq!(app_management.app_owner(exe), owner);
        }
        assert_eq!(snapshot(&[]).app_owner("douyin_tray.exe"), "douyin.exe");
    }

    #[test]
    fn a_links_owner_exclusion_does_not_disable_the_member() {
        let settings = snapshot(&[
            ("__app_link::b.exe", "a.exe"),
            ("__app_override::a.exe", r#"{"track":false}"#),
        ]);
        assert_eq!(settings.app_owner("b.exe"), "a.exe");
        assert!(settings.is_app_enabled("b.exe"));
        assert!(!settings.is_app_enabled("a.exe"));
    }
}
