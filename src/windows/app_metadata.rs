use super::{icon, packaged_app};
#[cfg(test)]
mod resource_tests {
    use super::*;
    use crate::windows::{handles::release_checks, resource::current_process_resource_snapshot};
    use std::cell::{Cell, RefCell};

    thread_local! {
        static TRACE: Cell<bool> = const { Cell::new(false) };
        static MARKS: RefCell<Vec<serde_json::Value>> = const { RefCell::new(Vec::new()) };
        static CALLS: Cell<u64> = const { Cell::new(0) };
    }

    pub(super) fn mark(phase: &str) {
        if phase == "before-com" {
            CALLS.with(|count| count.set(count.get() + 1));
        }
        if TRACE.with(Cell::get) {
            MARKS.with(|values| {
                values.borrow_mut().push(serde_json::json!({
                    "phase": phase,
                    "resources": current_process_resource_snapshot(),
                    "release_attempts_failures": release_checks::counts(),
                }))
            });
        }
    }

    #[test]
    #[ignore = "real installed Shell resource experiment"]
    fn shell_icon_resource_boundaries() {
        let mode = std::env::var("PINY_SHELL_RESOURCE_CASE").expect("explicit Shell case required");
        assert!(
            [
                "uncached",
                "cached",
                "missing",
                "com-only",
                "uncached-retained",
                "missing-retained",
                "uncached-pumped",
                "missing-pumped",
                "uncached-mta",
                "missing-mta",
                "parsing",
                "missing-parsing"
            ]
            .contains(&mode.as_str())
        );
        let aumid = if mode.starts_with("missing") {
            "Piny.Resource.Test.Does.Not.Exist!App"
        } else {
            "windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel"
        };
        let _retained = (mode.ends_with("-retained") || mode.ends_with("-pumped"))
            .then(|| ComApartmentGuard::initialize().unwrap());
        let _mta = mode
            .ends_with("-mta")
            .then(|| crate::windows::audio::ComGuard::initialize().unwrap());
        let baseline = current_process_resource_snapshot();
        let native_calls = || {
            if mode == "cached" {
                super::super::probe::shell_diagnostics().map_or(0, |stats| stats.requests)
            } else {
                CALLS.with(Cell::get)
            }
        };
        let mut warmed = None;
        for iteration in 0..=2_000 {
            TRACE.with(|trace| trace.set(iteration == 0));
            let icon = if mode == "com-only" {
                drop(ComApartmentGuard::initialize().unwrap());
                None
            } else if mode.ends_with("parsing") {
                let _com = ComApartmentGuard::initialize().unwrap();
                mark("before-com");
                let name = format!("shell:AppsFolder\\{aumid}");
                let name = name.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
                let item: Option<IShellItem> = unsafe {
                    windows::Win32::UI::Shell::SHCreateItemFromParsingName(
                        PCWSTR(name.as_ptr()),
                        None,
                    )
                    .ok()
                };
                item.and_then(|item| resolve_shell_item_value(item, ShellPresentationKind::Icon))
            } else if mode == "cached" {
                resolve_shell_app_icon(aumid)
            } else {
                request_shell_value(aumid, ShellPresentationKind::Icon)
            };
            assert_eq!(
                icon.is_some(),
                !mode.starts_with("missing") && mode != "com-only"
            );
            drop(icon);
            if mode.ends_with("-pumped") {
                pump_messages();
            }
            if iteration == 0 {
                MARKS.with(|marks| {
                    println!(
                        "SHELL_PHASES mode={mode} {}",
                        serde_json::to_string(&*marks.borrow()).unwrap()
                    )
                });
            }
            if matches!(iteration, 0 | 50 | 100 | 250 | 500 | 1_000 | 2_000) {
                let resource = current_process_resource_snapshot();
                println!(
                    "SHELL_RESOURCES {}",
                    serde_json::json!({
                        "mode": mode, "iteration": iteration, "resource": resource,
                        "native_calls": native_calls(), "baseline": baseline,
                        "release_attempts_failures": release_checks::counts()
                    })
                );
                if iteration == 50 {
                    warmed = Some(resource.clone());
                }
                if iteration == 2_000 {
                    let warmed = warmed.as_ref().unwrap();
                    assert_eq!(
                        resource.gdi_objects, warmed.gdi_objects,
                        "repeated extraction retained GDI objects"
                    );
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(
            native_calls(),
            if mode == "cached" {
                1
            } else if mode == "com-only" {
                0
            } else {
                2_001
            }
        );
        for [attempts, failed] in release_checks::counts() {
            assert_eq!(failed, 0, "native release failure in {attempts} attempts");
        }
        if mode.ends_with("-pumped") || mode.ends_with("-retained") {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while std::time::Instant::now() < until {
                if mode.ends_with("-pumped") {
                    pump_messages();
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            println!(
                "SHELL_SETTLED {}",
                serde_json::json!({
                    "mode": mode, "resource": current_process_resource_snapshot()
                })
            );
        }
    }

    fn pump_messages() {
        use windows::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
        };
        let mut message = MSG::default();
        for _ in 0..64 {
            if !unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
                break;
            }
            unsafe {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }
}
use std::collections::HashMap;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use windows::Win32::Foundation::{RPC_E_CHANGED_MODE, SIZE};
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::UI::Shell::{
    FOLDERID_AppsFolder, IShellItem, IShellItemImageFactory, KF_FLAG_DEFAULT,
    SHCreateItemInKnownFolder, SIGDN_NORMALDISPLAY, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY,
};
use windows::core::{Interface, PCWSTR};

const VERSION_INFO_NAME_KEYS: [&str; 3] = ["FileDescription", "ProductName", "CompanyName"];
const SHELL_ICON_SIZE: i32 = 64;
const SHELL_PRESENTATION_CACHE_MAX_ENTRIES: usize = 128;
const SHELL_PRESENTATION_CACHE_MAX_BYTES: usize = 16 * 1024 * 1024;
const SHELL_PRESENTATION_CACHE_TTL_MS: u64 = 10 * 60 * 1000;
const SHELL_PRESENTATION_PARTIAL_CACHE_TTL_MS: u64 = 30 * 1000;
const VERSION_INFO_MAX_BYTES: u32 = 4 * 1024 * 1024;

#[derive(Clone)]
struct ShellValueCacheEntry {
    value: Option<String>,
    cached_at_ms: u64,
}

#[derive(Clone, Copy)]
enum ShellPresentationKind {
    DisplayName,
    Icon,
}

struct ComApartmentGuard {
    owns_initialization: bool,
}

impl ComApartmentGuard {
    fn initialize() -> Option<Self> {
        let result = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if result.is_ok() {
            Some(Self {
                owns_initialization: true,
            })
        } else if result == RPC_E_CHANGED_MODE {
            Some(Self {
                owns_initialization: false,
            })
        } else {
            None
        }
    }
}

impl Drop for ComApartmentGuard {
    fn drop(&mut self) {
        if self.owns_initialization {
            unsafe { CoUninitialize() };
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct LangAndCodePage {
    language: u16,
    code_page: u16,
}

pub fn resolve_process_display_name(process_path: &str) -> Option<String> {
    super::probe::app_display_name(process_path, "")
}

fn resolve_process_display_name_native(process_path: &str) -> Option<String> {
    if process_path.trim().is_empty() {
        return None;
    }

    let path_wide: Vec<u16> = OsStr::new(process_path)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    let mut handle = 0u32;
    let size = unsafe { GetFileVersionInfoSizeW(PCWSTR(path_wide.as_ptr()), Some(&mut handle)) };
    if size == 0 || size > VERSION_INFO_MAX_BYTES {
        return None;
    }

    let mut version_data = vec![0u8; size as usize];
    unsafe {
        GetFileVersionInfoW(
            PCWSTR(path_wide.as_ptr()),
            Some(0),
            size,
            version_data.as_mut_ptr().cast(),
        )
        .ok()?;
    }

    for (language, code_page) in iter_version_translations(&version_data) {
        for key in VERSION_INFO_NAME_KEYS {
            if let Some(value) = query_version_string(&version_data, language, code_page, key)
                && !value.trim().is_empty()
            {
                return Some(value);
            }
        }
    }

    None
}

pub fn resolve_app_display_name(process_path: &str, app_user_model_id: &str) -> Option<String> {
    super::probe::app_display_name(process_path, app_user_model_id)
}

pub(super) fn resolve_app_display_name_native(
    process_path: &str,
    app_user_model_id: &str,
) -> Option<String> {
    select_display_name(resolve_shell_app_display_name(app_user_model_id), || {
        resolve_process_display_name_native(process_path)
    })
}

pub fn resolve_icon_base64(
    process_id: u32,
    process_path: &str,
    exe_name: &str,
    app_user_model_id: &str,
    window_class: &str,
    root_owner_hwnd: &str,
    hwnd: &str,
) -> Option<String> {
    super::probe::app_icon(super::probe::IconRequest {
        process_id,
        process_path: process_path.to_owned(),
        exe_name: exe_name.to_owned(),
        app_user_model_id: app_user_model_id.to_owned(),
        window_class: window_class.to_owned(),
        root_owner_hwnd: root_owner_hwnd.to_owned(),
        hwnd: hwnd.to_owned(),
    })
}

pub(super) fn resolve_icon_base64_native(
    process_id: u32,
    process_path: &str,
    exe_name: &str,
    app_user_model_id: &str,
    window_class: &str,
    root_owner_hwnd: &str,
    hwnd: &str,
) -> Option<String> {
    if !app_user_model_id.trim().is_empty() {
        return select_packaged_icon(
            resolve_shell_app_icon(app_user_model_id),
            || {
                resolve_icon_source_path(process_path, exe_name)
                    .and_then(|icon_source_path| icon::get_icon_base64(&icon_source_path))
            },
            || {
                icon::parse_hwnd(root_owner_hwnd)
                    .and_then(|root_owner_hwnd| {
                        packaged_app::find_descendant_window_for_process(
                            root_owner_hwnd,
                            process_id,
                        )
                    })
                    .and_then(|window| verified_window_icon(window, process_id, process_path))
            },
        );
    }

    let file_icon = resolve_icon_source_path(process_path, exe_name)
        .and_then(|icon_source_path| icon::get_icon_base64(&icon_source_path));
    if file_icon.is_some() || should_skip_window_icon_fallback(exe_name, window_class) {
        return file_icon;
    }

    [root_owner_hwnd, hwnd].into_iter().find_map(|value| {
        icon::parse_hwnd(value)
            .and_then(|window| verified_window_icon(window, process_id, process_path))
    })
}

fn verified_window_icon(
    window: windows::Win32::Foundation::HWND,
    process_id: u32,
    process_path: &str,
) -> Option<String> {
    if process_id == 0 || process_path.trim().is_empty() {
        return None;
    }
    let identity = || {
        let mut owner = 0;
        unsafe {
            windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(
                window,
                Some(&mut owner),
            );
        }
        if owner != process_id {
            return None;
        }
        super::foreground::process_identity(owner)
            .filter(|(_, path)| path.eq_ignore_ascii_case(process_path))
    };
    verified_icon_read(identity, || icon::get_window_icon_base64_from_hwnd(window))
}

fn verified_icon_read(
    mut identity: impl FnMut() -> Option<(u64, String)>,
    read: impl FnOnce() -> Option<String>,
) -> Option<String> {
    let before = identity()?;
    let icon = read()?;
    (identity().as_ref() == Some(&before)).then_some(icon)
}

fn select_display_name(
    shell_display_name: Option<String>,
    file_display_name: impl FnOnce() -> Option<String>,
) -> Option<String> {
    shell_display_name
        .filter(|name| !name.trim().is_empty())
        .or_else(|| file_display_name().filter(|name| !name.trim().is_empty()))
}

fn select_packaged_icon(
    shell_icon: Option<String>,
    file_icon: impl FnOnce() -> Option<String>,
    app_window_icon: impl FnOnce() -> Option<String>,
) -> Option<String> {
    shell_icon.or_else(file_icon).or_else(app_window_icon)
}

fn resolve_shell_app_display_name(app_user_model_id: &str) -> Option<String> {
    resolve_shell_value(
        app_user_model_id,
        ShellPresentationKind::DisplayName,
        shell_display_name_cache(),
    )
}

fn resolve_shell_app_icon(app_user_model_id: &str) -> Option<String> {
    resolve_shell_value(
        app_user_model_id,
        ShellPresentationKind::Icon,
        shell_icon_cache(),
    )
}

fn resolve_shell_value(
    app_user_model_id: &str,
    kind: ShellPresentationKind,
    cache: &Mutex<HashMap<String, ShellValueCacheEntry>>,
) -> Option<String> {
    let cache_key = app_user_model_id.trim().to_ascii_lowercase();
    if cache_key.is_empty() {
        return None;
    }
    let now_ms = now_ms();
    if let Some(cached) = read_shell_value_cache(cache, &cache_key, now_ms) {
        return cached;
    }

    let value = super::probe::shell(
        app_user_model_id,
        matches!(kind, ShellPresentationKind::Icon),
    );
    write_shell_value_cache(cache, cache_key, value.clone(), now_ms);
    value
}

fn request_shell_value(app_user_model_id: &str, kind: ShellPresentationKind) -> Option<String> {
    #[cfg(test)]
    resource_tests::mark("before-com");
    let apartment = ComApartmentGuard::initialize()?;
    #[cfg(test)]
    resource_tests::mark("after-com");
    let value = resolve_shell_value_on_current_thread(app_user_model_id, kind);
    #[cfg(test)]
    resource_tests::mark("after-interfaces-drop");
    drop(apartment);
    #[cfg(test)]
    resource_tests::mark("after-com-uninitialize");
    value
}

pub(super) fn request_shell_value_native(app_user_model_id: &str, icon: bool) -> Option<String> {
    request_shell_value(
        app_user_model_id,
        if icon {
            ShellPresentationKind::Icon
        } else {
            ShellPresentationKind::DisplayName
        },
    )
}

fn resolve_shell_value_on_current_thread(
    app_user_model_id: &str,
    kind: ShellPresentationKind,
) -> Option<String> {
    let aumid_wide = OsStr::new(app_user_model_id)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let shell_item: IShellItem = unsafe {
        SHCreateItemInKnownFolder(
            &FOLDERID_AppsFolder,
            KF_FLAG_DEFAULT,
            PCWSTR(aumid_wide.as_ptr()),
        )
        .ok()?
    };
    #[cfg(test)]
    resource_tests::mark("after-shell-item");
    resolve_shell_item_value(shell_item, kind)
}

fn resolve_shell_item_value(shell_item: IShellItem, kind: ShellPresentationKind) -> Option<String> {
    match kind {
        ShellPresentationKind::DisplayName => {
            let value = unsafe { shell_item.GetDisplayName(SIGDN_NORMALDISPLAY) }.ok()?;
            let display_name = unsafe { value.to_string().ok() };
            unsafe { CoTaskMemFree(Some(value.0.cast())) };
            display_name.filter(|name| !name.trim().is_empty())
        }
        ShellPresentationKind::Icon => {
            let factory = shell_item.cast::<IShellItemImageFactory>().ok()?;
            #[cfg(test)]
            resource_tests::mark("after-factory");
            let bitmap = unsafe {
                factory
                    .GetImage(
                        SIZE {
                            cx: SHELL_ICON_SIZE,
                            cy: SHELL_ICON_SIZE,
                        },
                        SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK,
                    )
                    .ok()
            };
            #[cfg(test)]
            resource_tests::mark("after-image");
            drop(factory);
            #[cfg(test)]
            resource_tests::mark("after-factory-drop");
            let result = bitmap.and_then(icon::owned_hbitmap_to_base64);
            #[cfg(test)]
            resource_tests::mark("after-bitmap-dc-drop");
            result
        }
    }
}

fn read_shell_value_cache(
    cache: &Mutex<HashMap<String, ShellValueCacheEntry>>,
    cache_key: &str,
    now_ms: u64,
) -> Option<Option<String>> {
    let mut cache = cache.lock().ok()?;
    let entry = cache.get(cache_key)?;
    if is_shell_value_cache_entry_fresh(entry, now_ms) {
        Some(entry.value.clone())
    } else {
        cache.remove(cache_key);
        None
    }
}

fn write_shell_value_cache(
    cache: &Mutex<HashMap<String, ShellValueCacheEntry>>,
    cache_key: String,
    value: Option<String>,
    now_ms: u64,
) {
    if let Ok(mut cache) = cache.lock() {
        prune_shell_value_cache(&mut cache, now_ms);
        cache.remove(&cache_key);
        let bytes = cache_key.len() + value.as_ref().map_or(0, String::len);
        if bytes > SHELL_PRESENTATION_CACHE_MAX_BYTES {
            return;
        }
        while cache.len() >= SHELL_PRESENTATION_CACHE_MAX_ENTRIES
            || shell_cache_bytes(&cache) + bytes > SHELL_PRESENTATION_CACHE_MAX_BYTES
        {
            if let Some(oldest_key) = cache
                .iter()
                .min_by_key(|(_, entry)| entry.cached_at_ms)
                .map(|(key, _)| key.clone())
            {
                cache.remove(&oldest_key);
            }
        }
        cache.insert(
            cache_key,
            ShellValueCacheEntry {
                value,
                cached_at_ms: now_ms,
            },
        );
    }
}

fn shell_cache_bytes(cache: &HashMap<String, ShellValueCacheEntry>) -> usize {
    cache
        .iter()
        .map(|(key, entry)| key.len() + entry.value.as_ref().map_or(0, String::len))
        .sum()
}

pub(super) fn shell_cache_stats() -> (usize, usize) {
    [shell_display_name_cache(), shell_icon_cache()]
        .into_iter()
        .filter_map(|cache| cache.try_lock().ok())
        .fold((0, 0), |(entries, bytes), cache| {
            (entries + cache.len(), bytes + shell_cache_bytes(&cache))
        })
}

fn is_shell_value_cache_entry_fresh(entry: &ShellValueCacheEntry, now_ms: u64) -> bool {
    let ttl_ms = if entry.value.is_some() {
        SHELL_PRESENTATION_CACHE_TTL_MS
    } else {
        SHELL_PRESENTATION_PARTIAL_CACHE_TTL_MS
    };
    now_ms >= entry.cached_at_ms && now_ms.saturating_sub(entry.cached_at_ms) <= ttl_ms
}

fn prune_shell_value_cache(cache: &mut HashMap<String, ShellValueCacheEntry>, now_ms: u64) {
    cache.retain(|_, entry| is_shell_value_cache_entry_fresh(entry, now_ms));
}

fn shell_display_name_cache() -> &'static Mutex<HashMap<String, ShellValueCacheEntry>> {
    static CACHE: OnceLock<Mutex<HashMap<String, ShellValueCacheEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn shell_icon_cache() -> &'static Mutex<HashMap<String, ShellValueCacheEntry>> {
    static CACHE: OnceLock<Mutex<HashMap<String, ShellValueCacheEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn now_ms() -> u64 {
    crate::windows::clock::unix_timestamp_millis_u64()
}

fn resolve_icon_source_path(process_path: &str, exe_name: &str) -> Option<String> {
    let trimmed_path = process_path.trim();
    if !trimmed_path.is_empty() {
        return Some(trimmed_path.to_string());
    }

    let exe = exe_name.trim();
    if exe.is_empty() {
        return None;
    }

    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
        candidates.push(
            Path::new(&local_app_data)
                .join("Microsoft")
                .join("WindowsApps")
                .join(exe),
        );
    }
    if let Ok(windows_dir) = std::env::var("WINDIR") {
        candidates.push(Path::new(&windows_dir).join("System32").join(exe));
        candidates.push(Path::new(&windows_dir).join(exe));
    }

    for path in candidates {
        if path.is_file() {
            return Some(path.to_string_lossy().to_string());
        }
    }

    Some(exe.to_string())
}

fn should_skip_window_icon_fallback(exe_name: &str, window_class: &str) -> bool {
    exe_name.eq_ignore_ascii_case("explorer.exe")
        && !matches!(
            window_class.to_ascii_lowercase().as_str(),
            "cabinetwclass" | "explorewclass"
        )
}

fn iter_version_translations(version_data: &[u8]) -> Vec<(u16, u16)> {
    let mut translations = Vec::new();
    let translation_key: Vec<u16> = "\\VarFileInfo\\Translation"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut buffer_ptr: *mut core::ffi::c_void = std::ptr::null_mut();
    let mut buffer_len = 0u32;

    let found_translation = unsafe {
        VerQueryValueW(
            version_data.as_ptr().cast(),
            PCWSTR(translation_key.as_ptr()),
            &mut buffer_ptr,
            &mut buffer_len,
        )
        .as_bool()
    };

    if found_translation
        && !buffer_ptr.is_null()
        && buffer_len >= std::mem::size_of::<LangAndCodePage>() as u32
    {
        let count = buffer_len as usize / std::mem::size_of::<LangAndCodePage>();
        let table =
            unsafe { std::slice::from_raw_parts(buffer_ptr as *const LangAndCodePage, count) };
        for entry in table {
            let pair = (entry.language, entry.code_page);
            if !translations.contains(&pair) {
                translations.push(pair);
            }
        }
    }

    for fallback in [(0x0804u16, 0x04B0u16), (0x0409u16, 0x04B0u16)] {
        if !translations.contains(&fallback) {
            translations.push(fallback);
        }
    }

    translations
}

fn query_version_string(
    version_data: &[u8],
    language: u16,
    code_page: u16,
    key: &str,
) -> Option<String> {
    let query_path = format!(
        "\\StringFileInfo\\{:04X}{:04X}\\{}",
        language, code_page, key
    );
    let query_wide: Vec<u16> = query_path
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut value_ptr: *mut core::ffi::c_void = std::ptr::null_mut();
    let mut value_len = 0u32;

    let found = unsafe {
        VerQueryValueW(
            version_data.as_ptr().cast(),
            PCWSTR(query_wide.as_ptr()),
            &mut value_ptr,
            &mut value_len,
        )
        .as_bool()
    };
    if !found || value_ptr.is_null() || value_len == 0 {
        return None;
    }

    let raw_slice =
        unsafe { std::slice::from_raw_parts(value_ptr as *const u16, value_len as usize) };
    let value = String::from_utf16_lossy(raw_slice);
    let trimmed = value.trim_matches('\0').trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::{
        SHELL_PRESENTATION_CACHE_MAX_ENTRIES, ShellValueCacheEntry,
        is_shell_value_cache_entry_fresh, read_shell_value_cache, select_display_name,
        select_packaged_icon, shell_display_name_cache, shell_icon_cache,
        should_skip_window_icon_fallback, write_shell_value_cache,
    };

    fn cache_test_guard() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
        LOCK.get_or_init(|| std::sync::Mutex::new(()))
            .lock()
            .unwrap()
    }

    #[test]
    fn cache_clock_rollback_invalidates_shell_presentation() {
        let cache = std::sync::Mutex::new(std::collections::HashMap::new());
        for value in [Some("presentation".into()), None] {
            write_shell_value_cache(&cache, "old".into(), value.clone(), 1_000_000);
            assert!(read_shell_value_cache(&cache, "old", 1_000_001).is_some());
            assert!(read_shell_value_cache(&cache, "old", 100_000).is_none());
            assert!(read_shell_value_cache(&cache, "old", 1_000_001).is_none());
            write_shell_value_cache(&cache, "old".into(), value.clone(), 1_000_000);
            write_shell_value_cache(&cache, "fresh".into(), value, 100_000);
            assert!(!cache.lock().unwrap().contains_key("old"));
            assert!(read_shell_value_cache(&cache, "fresh", 100_001).is_some());
        }
    }

    #[test]
    fn explorer_shell_surface_skips_window_icon_fallback() {
        assert!(should_skip_window_icon_fallback("explorer.exe", "Progman"));
        assert!(should_skip_window_icon_fallback("explorer.exe", "WorkerW"));
        assert!(!should_skip_window_icon_fallback(
            "explorer.exe",
            "CabinetWClass"
        ));
        assert!(!should_skip_window_icon_fallback("Code.exe", "Progman"));
    }

    #[test]
    fn packaged_display_name_prefers_shell_then_file_metadata() {
        assert_eq!(
            select_display_name(Some("Microsoft Store".into()), || panic!(
                "unused file lookup"
            )),
            Some("Microsoft Store".into())
        );
        assert_eq!(
            select_display_name(Some("  ".into()), || Some("WinStore".into())),
            Some("WinStore".into())
        );
    }

    #[test]
    fn delayed_window_icon_rejects_missing_changed_and_reused_processes() {
        for after in [None, Some((2, "a.exe".into())), Some((1, "b.exe".into()))] {
            let mut identities = [Some((1, "a.exe".into())), after].into_iter();
            assert_eq!(
                super::verified_icon_read(|| identities.next().flatten(), || Some("icon".into())),
                None
            );
        }
        assert_eq!(
            super::verified_icon_read(|| None, || panic!("unknown window must not be read")),
            None
        );
        assert_eq!(
            super::verified_icon_read(|| Some((1, "a.exe".into())), || Some("icon".into())),
            Some("icon".into())
        );
    }

    #[test]
    fn packaged_icon_stops_after_the_first_available_real_application_source() {
        use std::cell::Cell;

        let file_calls = Cell::new(0);
        let window_calls = Cell::new(0);
        assert_eq!(
            select_packaged_icon(
                Some("shell".into()),
                || {
                    file_calls.set(file_calls.get() + 1);
                    Some("file".into())
                },
                || {
                    window_calls.set(window_calls.get() + 1);
                    Some("window".into())
                },
            ),
            Some("shell".into())
        );
        assert_eq!(file_calls.get(), 0);
        assert_eq!(window_calls.get(), 0);

        assert_eq!(
            select_packaged_icon(
                None,
                || {
                    file_calls.set(file_calls.get() + 1);
                    Some("file".into())
                },
                || {
                    window_calls.set(window_calls.get() + 1);
                    Some("window".into())
                },
            ),
            Some("file".into())
        );
        assert_eq!(file_calls.get(), 1);
        assert_eq!(window_calls.get(), 0);

        assert_eq!(
            select_packaged_icon(
                None,
                || None,
                || {
                    window_calls.set(window_calls.get() + 1);
                    Some("window".into())
                },
            ),
            Some("window".into())
        );
        assert_eq!(window_calls.get(), 1);
    }

    #[test]
    fn missing_shell_value_retries_quickly() {
        let entry = ShellValueCacheEntry {
            value: None,
            cached_at_ms: 1_000,
        };

        assert!(is_shell_value_cache_entry_fresh(&entry, 20_000));
        assert!(!is_shell_value_cache_entry_fresh(&entry, 31_001));
    }

    #[test]
    fn resolved_shell_value_uses_positive_ttl() {
        let entry = ShellValueCacheEntry {
            value: Some("App".into()),
            cached_at_ms: 1_000,
        };

        assert!(is_shell_value_cache_entry_fresh(&entry, 600_000));
        assert!(!is_shell_value_cache_entry_fresh(&entry, 601_001));
    }

    #[test]
    fn shell_value_cache_stays_bounded() {
        let _guard = cache_test_guard();
        let cache = shell_display_name_cache();
        cache.lock().unwrap().clear();
        for index in 0..(SHELL_PRESENTATION_CACHE_MAX_ENTRIES + 8) {
            write_shell_value_cache(
                cache,
                format!("publisher.app{index}!main"),
                Some(format!("App {index}")),
                700_000 + index as u64,
            );
        }

        assert_eq!(
            cache.lock().unwrap().len(),
            SHELL_PRESENTATION_CACHE_MAX_ENTRIES
        );
        assert_eq!(
            read_shell_value_cache(
                cache,
                &format!(
                    "publisher.app{}!main",
                    SHELL_PRESENTATION_CACHE_MAX_ENTRIES + 7
                ),
                700_500,
            )
            .flatten(),
            Some(format!("App {}", SHELL_PRESENTATION_CACHE_MAX_ENTRIES + 7))
        );
    }

    #[test]
    fn shell_cache_rejects_oversized_values_and_evicts_by_bytes() {
        let cache = std::sync::Mutex::new(std::collections::HashMap::new());
        for index in 0..20 {
            write_shell_value_cache(
                &cache,
                format!("app-{index}"),
                Some("x".repeat(1024 * 1024)),
                index,
            );
        }
        assert!(
            super::shell_cache_bytes(&cache.lock().unwrap())
                <= super::SHELL_PRESENTATION_CACHE_MAX_BYTES
        );
        assert!(cache.lock().unwrap().len() < 20);
        write_shell_value_cache(
            &cache,
            "oversized".into(),
            Some("x".repeat(super::SHELL_PRESENTATION_CACHE_MAX_BYTES)),
            30,
        );
        assert!(!cache.lock().unwrap().contains_key("oversized"));
    }

    #[test]
    fn display_name_cache_does_not_suppress_icon_resolution() {
        let _guard = cache_test_guard();
        let display_cache = shell_display_name_cache();
        let icon_cache = shell_icon_cache();
        display_cache.lock().unwrap().clear();
        icon_cache.lock().unwrap().clear();
        write_shell_value_cache(
            display_cache,
            "publisher.app!main".into(),
            Some("App".into()),
            1_000,
        );

        assert_eq!(
            read_shell_value_cache(display_cache, "publisher.app!main", 2_000).flatten(),
            Some("App".into())
        );
        assert!(read_shell_value_cache(icon_cache, "publisher.app!main", 2_000).is_none());
    }
}
