use patina_activity::exporter::ExporterControl;
use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    fmt::Write as _,
    io,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, HANDLE, HWND, LPARAM, LRESULT, WAIT_FAILED, WPARAM},
        System::{
            LibraryLoader::GetModuleHandleW,
            RemoteDesktop::{
                NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification,
                WTSUnRegisterSessionNotification,
            },
            Threading::{CreateEventW, EVENT_MODIFY_STATE, INFINITE, OpenEventW, SetEvent},
        },
        UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, MSG,
            MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PBT_APMRESUMEAUTOMATIC,
            PBT_APMRESUMESUSPEND, PBT_APMSUSPEND, PM_REMOVE, PeekMessageW, PostQuitMessage,
            QS_ALLINPUT, RegisterClassW, UnregisterClassW, WINDOW_EX_STYLE, WM_ENDSESSION,
            WM_POWERBROADCAST, WM_QUERYENDSESSION, WM_QUIT, WM_WTSSESSION_CHANGE, WNDCLASSW,
            WS_POPUP,
        },
    },
    core::{HSTRING, w},
};

thread_local! {
    static EXPORTER: RefCell<Option<ExporterControl>> = const { RefCell::new(None) };
}

pub(super) struct StopEvent(OwnedHandle);

fn event_name(profile: &Path) -> HSTRING {
    let profile_bytes = profile.as_os_str().to_ascii_lowercase();
    let mut hash = Sha256::new();
    for unit in profile_bytes.encode_wide() {
        hash.update(unit.to_le_bytes());
    }
    let mut name = String::from(r"Local\Patina.Stop.");
    for byte in hash.finalize() {
        write!(name, "{byte:02x}").unwrap();
    }
    HSTRING::from(name)
}

impl StopEvent {
    pub(super) fn create(profile: &Path) -> io::Result<Self> {
        let handle = unsafe { CreateEventW(None, true, false, &event_name(profile))? };
        Ok(Self(unsafe { OwnedHandle::from_raw_handle(handle.0) }))
    }
}

pub(super) fn stop(profile: &Path) -> io::Result<()> {
    let name = event_name(profile);
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if super::lock_profile(profile)?.is_some() {
            return Ok(());
        }
        match unsafe { OpenEventW(EVENT_MODIFY_STATE, false, &name) } {
            Ok(handle) => {
                let event = unsafe { OwnedHandle::from_raw_handle(handle.0) };
                unsafe { SetEvent(HANDLE(event.as_raw_handle()))? };
            }
            Err(error) if error.code() == ERROR_FILE_NOT_FOUND.to_hresult() => {}
            Err(error) => return Err(error.into()),
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "等待 Patina 停止录制超时",
            ));
        }
        thread::sleep(Duration::from_millis(50));
    }
}

pub(super) fn run(stop: StopEvent, exporter: ExporterControl) -> io::Result<()> {
    let instance = unsafe { GetModuleHandleW(None)? }.into();
    let class = w!("Patina.Background");
    let window_class = WNDCLASSW {
        hInstance: instance,
        lpszClassName: class,
        lpfnWndProc: Some(dispatch),
        ..Default::default()
    };
    if unsafe { RegisterClassW(&window_class) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let result = (|| {
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                w!(""),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance),
                None,
            )?
        };
        let result = (|| {
            unsafe { WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION)? };
            EXPORTER.with(|current| current.replace(Some(exporter)));
            let result = wait(&stop);
            EXPORTER.with(|current| current.take());
            unsafe {
                let _ = WTSUnRegisterSessionNotification(hwnd);
            }
            result
        })();
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        result
    })();
    unsafe {
        let _ = UnregisterClassW(class, Some(instance));
    }
    result
}

fn wait(stop: &StopEvent) -> io::Result<()> {
    let handle = HANDLE(stop.0.as_raw_handle());
    loop {
        let wake = unsafe {
            MsgWaitForMultipleObjectsEx(Some(&[handle]), INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
        };
        if wake == WAIT_FAILED {
            return Err(io::Error::last_os_error());
        }
        if wake.0 == 0 {
            return Ok(());
        }
        let mut message = MSG::default();
        for _ in 0..64 {
            if !unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
                break;
            }
            if message.message == WM_QUIT {
                return Ok(());
            }
            unsafe {
                DispatchMessageW(&message);
            }
        }
    }
}

unsafe extern "system" fn dispatch(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let event = match (message, w.0 as u32) {
        (WM_WTSSESSION_CHANGE, 7) => Some("lock"),
        (WM_WTSSESSION_CHANGE, 8) => Some("unlock"),
        (WM_POWERBROADCAST, PBT_APMSUSPEND) => Some("suspend"),
        (WM_POWERBROADCAST, PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND) => Some("resume"),
        _ => None,
    };
    if let Some(event) = event {
        EXPORTER.with(|current| {
            if let Some(exporter) = current.borrow().as_ref() {
                exporter.power(event);
            }
        });
        return LRESULT(1);
    }
    match message {
        WM_QUERYENDSESSION => LRESULT(1),
        WM_ENDSESSION if w.0 != 0 => {
            unsafe {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, message, w, l) },
    }
}
