use super::{ComGuard, snapshot_from_sessions};
use crate::model::AudioSnapshot;
use std::collections::BTreeMap;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, SyncSender, TrySendError},
};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::{
    AudioSessionStateExpired, DEVICE_STATE, EDataFlow, ERole, IAudioSessionControl,
    IAudioSessionControl2, IAudioSessionManager2, IAudioSessionNotification,
    IAudioSessionNotification_Impl, IMMDevice, IMMDeviceEnumerator, IMMNotificationClient,
    IMMNotificationClient_Impl, MMDeviceEnumerator, eMultimedia, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows::core::{AgileReference, Interface, PCWSTR, PWSTR, Ref, implement};
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, Write};
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command, Stdio};
    use windows::Win32::Media::Audio::{
        AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, DEVICE_STATE_ACTIVE, IAudioClient,
        IAudioRenderClient,
    };

    struct SilentSession(IAudioClient);
    impl Drop for SilentSession {
        fn drop(&mut self) {
            let _ = unsafe { self.0.Stop() };
        }
    }

    pub(super) fn verify_lifecycle() {
        let mut probe = AudioSessionProbe::new().unwrap();
        probe.query(super::super::now_ms()).unwrap();
        let initial_id = probe.endpoint.as_ref().unwrap().id.clone();
        let initial_manager = probe.endpoint.as_ref().unwrap().manager.as_raw();
        let received = probe.endpoint.as_ref().unwrap().received.clone();
        let before_notifications = received.load(Ordering::Relaxed);
        for _ in 0..32 {
            probe.query(super::super::now_ms()).unwrap();
            assert_eq!(
                probe.endpoint.as_ref().unwrap().manager.as_raw(),
                initial_manager
            );
        }

        let (mut client, lines) = SilentClient::start();
        let identity = wait_line(&lines, "AUDIO_CLIENT_READY ");
        let client_pid = client.0.id();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let snapshot = probe.query(super::super::now_ms()).unwrap();
            if received.load(Ordering::Relaxed) > before_notifications
                && probe
                    .endpoint
                    .as_ref()
                    .unwrap()
                    .sessions
                    .contains_key(&identity)
                && snapshot.sessions.iter().any(|s| s.process_id == client_pid)
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "new audio session was not observed"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(
            probe.endpoint.as_ref().unwrap().manager.as_raw(),
            initial_manager
        );
        client.command("stop");
        wait_line(&lines, "AUDIO_CLIENT_STOPPED");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let snapshot = probe.query(super::super::now_ms()).unwrap();
            if !snapshot.sessions.iter().any(|s| s.process_id == client_pid) {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "stopped audio session remained active"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        println!(
            "AUDIO_LIFECYCLE manager reused; real new silent session notification and stop observed"
        );

        let notification = probe.endpoint.as_ref().unwrap().notification.clone();
        let session = probe.endpoint.as_ref().unwrap().sessions[&identity]
            .cast::<IAudioSessionControl>()
            .unwrap();
        for _ in 0..=SESSION_CAPACITY {
            unsafe { notification.OnSessionCreated(&session) }.unwrap();
        }
        assert!(probe.query(super::super::now_ms()).is_err());
        assert!(probe.endpoint.is_none());
        drop(notification);
        probe.query(super::super::now_ms()).unwrap();
        assert_eq!(probe.endpoint.as_ref().unwrap().id, initial_id);
        assert!(
            probe
                .query_device(
                    super::super::now_ms(),
                    Err("test endpoint unavailable".into())
                )
                .is_err()
        );
        assert!(probe.endpoint.is_none());
        probe.query(super::super::now_ms()).unwrap();
        println!(
            "AUDIO_LIFECYCLE overflow and unavailable endpoint cleared inventory; next request rebuilt"
        );

        unsafe {
            probe
                .device_notification
                .OnDeviceStateChanged(PCWSTR::null(), DEVICE_STATE_ACTIVE)
        }
        .unwrap();
        assert!(probe.device_changed.load(Ordering::Acquire));
        probe.query(super::super::now_ms()).unwrap();
        assert!(!probe.device_changed.load(Ordering::Acquire));
        println!("AUDIO_LIFECYCLE device notification invalidated retained manager");

        let devices = unsafe {
            probe
                .devices
                .EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)
        }
        .unwrap();
        let mut changed = false;
        for index in 0..unsafe { devices.GetCount() }.unwrap() {
            let candidate = unsafe { devices.Item(index) }.unwrap();
            let id = task_string(unsafe { candidate.GetId() }.unwrap()).unwrap();
            if id != initial_id {
                probe
                    .query_device(super::super::now_ms(), Ok(candidate))
                    .unwrap();
                assert_eq!(probe.endpoint.as_ref().unwrap().id, id);
                probe.query(super::super::now_ms()).unwrap();
                assert_eq!(probe.endpoint.as_ref().unwrap().id, initial_id);
                changed = true;
                break;
            }
        }
        println!("AUDIO_LIFECYCLE alternate active endpoint exercised={changed}");
        drop(session);
        client.command("exit");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while client.0.try_wait().unwrap().is_none() {
            assert!(
                std::time::Instant::now() < deadline,
                "silent client did not exit"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(client.0.wait().unwrap().success());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            probe.query(super::super::now_ms()).unwrap();
            if !probe
                .endpoint
                .as_ref()
                .unwrap()
                .sessions
                .contains_key(&identity)
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "expired session was retained"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        println!("AUDIO_LIFECYCLE disconnected session expired and was released");
    }

    struct SilentClient(Child);

    impl SilentClient {
        fn start() -> (Self, Receiver<String>) {
            let child = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "windows::audio::resource_tests::audio_resource_boundaries",
                    "--ignored",
                    "--nocapture",
                ])
                .env("PINY_AUDIO_RESOURCE_CASE", "silent-client")
                .creation_flags(0x08000000)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit())
                .spawn()
                .unwrap();
            let mut owner = Self(child);
            let output = owner.0.stdout.take().unwrap();
            let (sender, receiver) = mpsc::sync_channel(16);
            std::thread::spawn(move || {
                for line in std::io::BufReader::new(output)
                    .lines()
                    .map_while(Result::ok)
                {
                    let _ = sender.try_send(line);
                }
            });
            (owner, receiver)
        }

        fn command(&mut self, command: &str) {
            writeln!(self.0.stdin.as_mut().unwrap(), "{command}").unwrap();
            self.0.stdin.as_mut().unwrap().flush().unwrap();
        }
    }

    impl Drop for SilentClient {
        fn drop(&mut self) {
            if self.0.try_wait().ok().flatten().is_none() {
                let _ = self.0.kill();
            }
            let _ = self.0.wait();
        }
    }

    fn wait_line(lines: &Receiver<String>, prefix: &str) -> String {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let line = lines
                .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                .expect("silent client handshake timed out");
            if let Some(value) = line.strip_prefix(prefix) {
                return value.to_owned();
            }
        }
    }

    pub(super) fn run_silent_client() {
        let _apartment = ComGuard::initialize().unwrap();
        let devices: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.unwrap();
        let device = unsafe { devices.GetDefaultAudioEndpoint(eRender, eMultimedia) }.unwrap();
        let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }.unwrap();
        let client = SilentSession(client);
        let format = unsafe { client.0.GetMixFormat() }.unwrap();
        let guid = windows::core::GUID::from_u128(uuid::Uuid::new_v4().as_u128());
        let initialized = unsafe {
            client.0.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                0,
                1_000_000,
                0,
                format,
                Some(&guid),
            )
        };
        unsafe { CoTaskMemFree(Some(format.cast())) };
        initialized.unwrap();
        let session: IAudioSessionControl2 =
            unsafe { client.0.GetService::<IAudioSessionControl>() }
                .unwrap()
                .cast()
                .unwrap();
        let identity =
            task_string(unsafe { session.GetSessionInstanceIdentifier() }.unwrap()).unwrap();
        let render: IAudioRenderClient = unsafe { client.0.GetService() }.unwrap();
        let frames = unsafe { client.0.GetBufferSize() }.unwrap();
        unsafe {
            render.GetBuffer(frames).unwrap();
            render
                .ReleaseBuffer(frames, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)
                .unwrap();
            client.0.Start().unwrap();
        }
        println!("AUDIO_CLIENT_READY {identity}");
        std::io::stdout().flush().unwrap();
        let (sender, receiver) = mpsc::sync_channel(4);
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                if sender.try_send(line).is_err() {
                    break;
                }
            }
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while let Ok(command) =
            receiver.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
        {
            match command.as_str() {
                "stop" => {
                    unsafe { client.0.Stop() }.unwrap();
                    println!("AUDIO_CLIENT_STOPPED");
                    std::io::stdout().flush().unwrap();
                }
                "exit" => break,
                _ => panic!("unexpected silent client command"),
            }
        }
    }
}

const SESSION_CAPACITY: usize = 1_024;

pub(crate) struct AudioSessionProbe {
    endpoint: Option<EndpointSessions>,
    devices: IMMDeviceEnumerator,
    device_notification: IMMNotificationClient,
    device_changed: Arc<AtomicBool>,
    _apartment: ComGuard,
}

impl AudioSessionProbe {
    pub(crate) fn new() -> Result<Self, String> {
        let apartment = ComGuard::initialize()?;
        let devices: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
                .map_err(|error| format!("creating audio device enumerator failed: {error}"))?;
        let device_changed = Arc::new(AtomicBool::new(false));
        let device_notification: IMMNotificationClient =
            DeviceNotification(device_changed.clone()).into();
        unsafe { devices.RegisterEndpointNotificationCallback(&device_notification) }
            .map_err(|error| format!("registering audio device notifications failed: {error}"))?;
        Ok(Self {
            endpoint: None,
            devices,
            device_notification,
            device_changed,
            _apartment: apartment,
        })
    }

    pub(crate) fn query(&mut self, now_ms: i64) -> Result<AudioSnapshot, String> {
        let device = unsafe { self.devices.GetDefaultAudioEndpoint(eRender, eMultimedia) }
            .map_err(|error| format!("loading default audio endpoint failed: {error}"));
        self.query_device(now_ms, device)
    }

    fn query_device(
        &mut self,
        now_ms: i64,
        device: Result<IMMDevice, String>,
    ) -> Result<AudioSnapshot, String> {
        if self.device_changed.swap(false, Ordering::AcqRel) {
            self.endpoint = None;
        }
        let result = device.and_then(|device| self.query_current_endpoint(now_ms, &device));
        let result = if self.device_changed.load(Ordering::Acquire) {
            Err("audio device changed during query".into())
        } else {
            result
        };
        if result.is_err() {
            self.endpoint = None;
        }
        result
    }

    fn query_current_endpoint(
        &mut self,
        now_ms: i64,
        device: &IMMDevice,
    ) -> Result<AudioSnapshot, String> {
        let id = task_string(
            unsafe { device.GetId() }
                .map_err(|error| format!("reading audio endpoint identity failed: {error}"))?,
        )?;
        if self
            .endpoint
            .as_ref()
            .is_none_or(|current| current.id != id)
        {
            self.endpoint = None;
            self.endpoint = Some(EndpointSessions::new(id, device)?);
        }
        let current = self.endpoint.as_mut().ok_or("audio endpoint unavailable")?;
        current.refresh()?;
        #[cfg(test)]
        super::resource_tests::inventory(current.sessions.len() as i32);
        snapshot_from_sessions(now_ms, current.sessions.values().cloned())
    }
}

impl Drop for AudioSessionProbe {
    fn drop(&mut self) {
        let _ = unsafe {
            self.devices
                .UnregisterEndpointNotificationCallback(&self.device_notification)
        };
        self.endpoint = None;
    }
}

struct EndpointSessions {
    id: String,
    manager: IAudioSessionManager2,
    notification: IAudioSessionNotification,
    incoming: Receiver<windows::core::Result<AgileReference<IAudioSessionControl>>>,
    overflow: Arc<AtomicBool>,
    sessions: BTreeMap<String, IAudioSessionControl2>,
    #[cfg(test)]
    received: Arc<std::sync::atomic::AtomicUsize>,
}

impl EndpointSessions {
    fn new(id: String, device: &IMMDevice) -> Result<Self, String> {
        let manager = unsafe { device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) }
            .map_err(|error| format!("activating audio session manager failed: {error}"))?;
        let (sender, incoming) = mpsc::sync_channel(SESSION_CAPACITY);
        let overflow = Arc::new(AtomicBool::new(false));
        #[cfg(test)]
        let received = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let notification: IAudioSessionNotification = SessionNotification {
            sender,
            overflow: overflow.clone(),
            #[cfg(test)]
            received: received.clone(),
        }
        .into();
        unsafe { manager.RegisterSessionNotification(&notification) }
            .map_err(|error| format!("registering audio sessions failed: {error}"))?;
        let mut current = Self {
            id,
            manager,
            notification,
            incoming,
            overflow,
            sessions: BTreeMap::new(),
            #[cfg(test)]
            received,
        };
        current.enumerate()?;
        current.refresh()?;
        Ok(current)
    }

    fn enumerate(&mut self) -> Result<(), String> {
        let initial = unsafe { self.manager.GetSessionEnumerator() }
            .map_err(|error| format!("loading audio sessions failed: {error}"))?;
        let count = unsafe { initial.GetCount() }
            .map_err(|error| format!("reading audio session count failed: {error}"))?;
        if !(0..=SESSION_CAPACITY as i32).contains(&count) {
            return Err("audio session inventory exceeds capacity".into());
        }
        for index in 0..count {
            let session = unsafe { initial.GetSession(index) }
                .map_err(|error| format!("reading audio session at {index} failed: {error}"))?;
            self.insert(session)?;
        }
        Ok(())
    }

    fn insert(&mut self, session: IAudioSessionControl) -> Result<(), String> {
        let session = session
            .cast::<IAudioSessionControl2>()
            .map_err(|error| format!("casting audio session failed: {error}"))?;
        if unsafe { session.GetState() }.map_err(|error| error.to_string())?
            == AudioSessionStateExpired
        {
            return Ok(());
        }
        let id = task_string(
            unsafe { session.GetSessionInstanceIdentifier() }
                .map_err(|error| format!("reading audio session identity failed: {error}"))?,
        )?;
        if !self.sessions.contains_key(&id) && self.sessions.len() >= SESSION_CAPACITY {
            return Err("audio session inventory exceeds capacity".into());
        }
        self.sessions.entry(id).or_insert(session);
        Ok(())
    }

    fn refresh(&mut self) -> Result<(), String> {
        if self.overflow.load(Ordering::Acquire) {
            return Err("audio session notifications exceeded capacity".into());
        }
        let mut expired = Vec::new();
        for (id, session) in &self.sessions {
            let state = unsafe { session.GetState() }
                .map_err(|error| format!("reading audio session state failed: {error}"))?;
            if state == AudioSessionStateExpired {
                expired.push(id.clone());
            }
        }
        for id in expired {
            self.sessions.remove(&id);
        }
        for _ in 0..SESSION_CAPACITY {
            match self.incoming.try_recv() {
                Ok(reference) => {
                    let session = reference
                        .and_then(|reference| reference.resolve())
                        .map_err(|error| format!("receiving audio session failed: {error}"))?;
                    self.insert(session)?;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    return Err("audio session notifications disconnected".into());
                }
            }
        }
        if self.overflow.load(Ordering::Acquire) {
            return Err("audio session notifications exceeded capacity".into());
        }
        Ok(())
    }
}

#[implement(IMMNotificationClient)]
struct DeviceNotification(Arc<AtomicBool>);

impl IMMNotificationClient_Impl for DeviceNotification_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> windows::core::Result<()> {
        self.0.store(true, Ordering::Release);
        Ok(())
    }

    fn OnDeviceAdded(&self, _: &PCWSTR) -> windows::core::Result<()> {
        self.0.store(true, Ordering::Release);
        Ok(())
    }

    fn OnDeviceRemoved(&self, _: &PCWSTR) -> windows::core::Result<()> {
        self.0.store(true, Ordering::Release);
        Ok(())
    }

    fn OnDefaultDeviceChanged(
        &self,
        flow: EDataFlow,
        role: ERole,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        if flow == eRender && role == eMultimedia {
            self.0.store(true, Ordering::Release);
        }
        Ok(())
    }

    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> windows::core::Result<()> {
        Ok(())
    }
}

impl Drop for EndpointSessions {
    fn drop(&mut self) {
        let _ = unsafe {
            self.manager
                .UnregisterSessionNotification(&self.notification)
        };
    }
}

#[implement(IAudioSessionNotification)]
struct SessionNotification {
    sender: SyncSender<windows::core::Result<AgileReference<IAudioSessionControl>>>,
    overflow: Arc<AtomicBool>,
    #[cfg(test)]
    received: Arc<std::sync::atomic::AtomicUsize>,
}

impl IAudioSessionNotification_Impl for SessionNotification_Impl {
    fn OnSessionCreated(&self, session: Ref<IAudioSessionControl>) -> windows::core::Result<()> {
        #[cfg(test)]
        self.received.fetch_add(1, Ordering::Relaxed);
        if let Some(session) = session.as_ref() {
            match self.sender.try_send(AgileReference::new(session)) {
                Ok(()) | Err(TrySendError::Disconnected(_)) => (),
                Err(TrySendError::Full(_)) => self.overflow.store(true, Ordering::Release),
            }
        } else {
            self.overflow.store(true, Ordering::Release);
        }
        Ok(())
    }
}

#[cfg(test)]
pub(super) fn verify_lifecycle() {
    tests::verify_lifecycle();
}

#[cfg(test)]
pub(super) fn run_silent_client() {
    tests::run_silent_client();
}

fn task_string(value: PWSTR) -> Result<String, String> {
    let result = unsafe { value.to_string() }
        .map_err(|error| format!("reading audio identity string failed: {error}"));
    unsafe { CoTaskMemFree(Some(value.0.cast())) };
    result
}
