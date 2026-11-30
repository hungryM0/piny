use gpui_kit::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::HWND;

pub(crate) use patina_windows_integration::enable_monitor_dpi;

pub(crate) fn hwnd(window: &Window) -> Result<HWND, String> {
    let raw = HasWindowHandle::window_handle(window).map_err(|e| e.to_string())?;
    let RawWindowHandle::Win32(raw) = raw.as_raw() else {
        return Err("expected a Windows window".into());
    };
    Ok(HWND(raw.hwnd.get() as _))
}
