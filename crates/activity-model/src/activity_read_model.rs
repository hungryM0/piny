pub const HOUR_MS: i64 = 60 * 60 * 1000;
pub const ANONYMOUS_ACTIVITY_KEY: &str = "activity:anonymous";
pub const ANONYMOUS_ACTIVITY_NAME: &str = "匿名";

#[derive(Clone, Debug, PartialEq)]
pub struct OwnedActivityRange<T> {
    pub start_ms: i64,
    pub end_ms: i64,
    pub value: T,
}

pub fn normalize_app_key(exe_name: &str) -> Option<String> {
    let normalized = exe_name
        .trim()
        .trim_matches('"')
        .trim()
        .to_ascii_lowercase();
    if normalized.is_empty() {
        return None;
    }
    if normalized.ends_with(".exe") {
        Some(normalized)
    } else {
        Some(format!("{normalized}.exe"))
    }
}

const LIFECYCLE_MARKERS: &[&str] = &[
    "setup",
    "install",
    "installer",
    "uninstall",
    "uninstaller",
    "unins",
    "unins000",
    "update",
    "updater",
    "upgrade",
    "remove",
    "maintenance",
    "maintenancetool",
];

const LIFECYCLE_TITLE_MARKERS: &[&str] = &[
    "setup",
    "install",
    "installer",
    "installation",
    "installing",
    "uninstall",
    "uninstaller",
    "uninstallation",
    "uninstalling",
    "unins",
    "unins000",
    "update",
    "updater",
    "updating",
    "upgrade",
    "remove",
    "maintenance",
    "maintenancetool",
];

const LIFECYCLE_BUILD_TOKENS: &[&str] = &[
    "win", "windows", "x64", "x86", "amd64", "arm64", "ia32", "portable", "release", "latest",
    "beta", "alpha", "nightly", "stable", "desktop", "app",
];

const NON_TRACKABLE_EXES: &[&str] = &[
    "",
    "msiexec",
    "uninstall",
    "unins000",
    "unins",
    "un_a",
    "hrupdate",
    "control",
    "consent",
    "csrss",
    "dwm",
    "fontdrvhost",
    "gameinputsvc",
    "logonui",
    "lsass",
    "mmc",
    "regedit",
    "runtimebroker",
    "services",
    "sihost",
    "smss",
    "system",
    "svchost",
    "usoclient",
    "wininit",
    "winlogon",
    "wuauclt",
    "applicationframehost",
    "lockapp",
    "openwith",
    "pickerhost",
    "searchhost",
    "shellhost",
    "shellexperiencehost",
    "startmenuexperiencehost",
    "taskhostw",
    "taskmgr",
    "textinputhost",
];

fn normalized_executable(exe_name: &str) -> String {
    exe_name
        .trim()
        .trim_matches('"')
        .trim()
        .to_ascii_lowercase()
}

fn executable_stem(normalized_exe: &str) -> &str {
    normalized_exe
        .strip_suffix(".exe")
        .unwrap_or(normalized_exe)
}

fn lifecycle_tokens(stem: &str) -> Vec<&str> {
    stem.split(|ch: char| ch == '-' || ch == '_' || ch == '.' || ch.is_whitespace())
        .filter(|token| !token.is_empty())
        .collect()
}

fn normalized_identity(value: &str) -> String {
    value
        .trim()
        .to_ascii_lowercase()
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .collect()
}

fn is_standalone_uninstaller(stem: &str) -> bool {
    matches!(
        normalized_identity(stem).as_str(),
        "geek"
            | "geekuninstaller"
            | "revouninstaller"
            | "revouninstallerpro"
            | "iobituninstaller"
            | "hibituninstaller"
            | "bcuninstaller"
            | "bulkcrapuninstaller"
            | "uninstalr"
    )
}

fn compact_lifecycle_parts(stem: &str) -> Option<(&str, &'static str)> {
    for marker in LIFECYCLE_MARKERS {
        if let Some(base) = stem.strip_suffix(marker) {
            if base.len() >= 2 && base.bytes().any(|byte| byte.is_ascii_alphabetic()) {
                return Some((base, *marker));
            }
        }
    }
    None
}

fn equivalent_metadata_stem(stem: &str) -> &str {
    match stem {
        "weixin" => "wechat",
        value => value,
    }
}

fn compact_metadata_matches(stem: &str, value: &str) -> bool {
    let Some((base, marker)) = compact_lifecycle_parts(stem) else {
        return false;
    };
    let metadata = normalized_identity(value);
    if metadata == stem {
        return true;
    }
    compact_lifecycle_parts(&metadata).is_some_and(|(metadata_base, metadata_marker)| {
        marker == metadata_marker
            && equivalent_metadata_stem(base) == equivalent_metadata_stem(metadata_base)
    })
}

fn is_version_like(token: &str) -> bool {
    let raw = token.strip_prefix('v').unwrap_or(token);
    if raw.is_empty() {
        return false;
    }
    if raw.bytes().all(|byte| byte.is_ascii_digit()) {
        return true;
    }
    let segments = raw.split('.').collect::<Vec<_>>();
    (2..=6).contains(&segments.len())
        && segments
            .iter()
            .all(|segment| !segment.is_empty() && segment.bytes().all(|byte| byte.is_ascii_digit()))
}

fn has_lifecycle_signal(value: &str) -> bool {
    let normalized = value.trim().to_ascii_lowercase();
    if normalized.is_empty() {
        return false;
    }
    if ["安装", "卸载", "更新", "维护工具"]
        .iter()
        .any(|marker| normalized.contains(marker))
    {
        return true;
    }
    normalized
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|token| !token.is_empty())
        .any(|token| LIFECYCLE_TITLE_MARKERS.contains(&token))
}

pub fn activity_fact_requires_metadata_check(exe_name: &str) -> bool {
    let normalized = normalized_executable(exe_name);
    let stem = executable_stem(&normalized);
    let tokens = lifecycle_tokens(stem);
    normalized == "launcher.exe"
        || normalized == "launcher"
        || compact_lifecycle_parts(stem).is_some()
        || (tokens.len() >= 2
            && tokens.iter().any(|token| is_version_like(token))
            && tokens
                .iter()
                .any(|token| LIFECYCLE_BUILD_TOKENS.contains(token)))
}

pub fn should_track_activity_fact(exe_name: &str, app_name: &str, window_title: &str) -> bool {
    let normalized = normalized_executable(exe_name);
    let stem = executable_stem(&normalized);
    if normalized.ends_with(".tmp") || NON_TRACKABLE_EXES.contains(&stem) {
        return false;
    }
    if !is_standalone_uninstaller(stem) {
        if LIFECYCLE_MARKERS.contains(&stem) {
            return false;
        }
        if compact_lifecycle_parts(stem).is_some()
            && (compact_metadata_matches(stem, app_name)
                || compact_metadata_matches(stem, window_title))
        {
            return false;
        }
        let tokens = lifecycle_tokens(stem);
        if tokens.len() >= 2 && tokens.iter().any(|token| LIFECYCLE_MARKERS.contains(token)) {
            return false;
        }
    }

    let tokens = lifecycle_tokens(stem);
    if tokens.len() >= 2
        && tokens.iter().any(|token| is_version_like(token))
        && tokens
            .iter()
            .any(|token| LIFECYCLE_BUILD_TOKENS.contains(token))
        && (has_lifecycle_signal(app_name) || has_lifecycle_signal(window_title))
    {
        return false;
    }
    if matches!(normalized.as_str(), "launcher" | "launcher.exe")
        && [app_name, window_title]
            .iter()
            .any(|value| normalized_identity(value) == "wallpaperenginelauncher")
    {
        return false;
    }
    true
}

pub fn floor_to_hour(timestamp_ms: i64) -> i64 {
    timestamp_ms.div_euclid(HOUR_MS) * HOUR_MS
}

pub fn ceil_to_hour(timestamp_ms: i64) -> i64 {
    if timestamp_ms.rem_euclid(HOUR_MS) == 0 {
        timestamp_ms
    } else {
        floor_to_hour(timestamp_ms) + HOUR_MS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_lifecycle_facts_match_the_frontend_read_model_contract() {
        assert!(!should_track_activity_fact(
            "alma-0.0.750-win-x64.exe",
            "Alma",
            "Alma 安装"
        ));
        assert!(should_track_activity_fact(
            "alma-0.0.750-win-x64.exe",
            "Alma",
            "Alma"
        ));
        assert!(!should_track_activity_fact(
            "weixinupdate.exe",
            "WeChatUpdate",
            ""
        ));
        assert!(should_track_activity_fact(
            "productupdate.exe",
            "Productivity Update",
            ""
        ));
        assert!(!should_track_activity_fact(
            "launcher.exe",
            "Wallpaper Engine Launcher",
            ""
        ));
        assert!(should_track_activity_fact(
            "geek-uninstaller.exe",
            "Geek Uninstaller",
            ""
        ));
    }
}
