use crate::model::{
    AudioProbeStatus, AudioSessionFact, AudioSignalState, AudioSnapshot,
    SustainedParticipationSignalMatchResult, SustainedParticipationSignalSnapshot,
    SustainedParticipationSignalSource, evaluate_sustained_participation_signal,
    sustained_participation_app_identity,
};
mod native;
#[cfg(test)]
mod resource_tests {
    use super::*;
    use crate::windows::resource::current_process_resource_snapshot;
    use std::cell::{Cell, RefCell};
    use windows::Win32::Media::Audio::{
        IAudioSessionManager2, IMMDeviceEnumerator, MMDeviceEnumerator, eMultimedia, eRender,
    };
    use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
    use windows::core::Interface;

    thread_local! {
        static TRACE: Cell<bool> = const { Cell::new(false) };
        static MARKS: RefCell<Vec<serde_json::Value>> = const { RefCell::new(Vec::new()) };
        static INVENTORY: Cell<i32> = const { Cell::new(0) };
    }
    pub(super) fn inventory(count: i32) {
        INVENTORY.with(|value| value.set(count));
    }
    pub(super) fn mark(phase: &str) {
        if TRACE.with(Cell::get) {
            MARKS.with(|values| {
                values.borrow_mut().push(serde_json::json!({
                    "phase": phase, "resources": current_process_resource_snapshot(),
                }))
            });
        }
    }

    #[test]
    #[ignore = "real WASAPI allocation attribution experiment"]
    fn audio_resource_boundaries() {
        let mode = std::env::var("PINY_AUDIO_RESOURCE_CASE")
            .expect("explicit audio experiment case required");
        assert!(
            [
                "echo",
                "device",
                "query",
                "activation-query",
                "lifecycle",
                "silent-client",
                "manager",
                "enumerator",
                "retained-enumerator"
            ]
            .contains(&mode.as_str())
        );
        if mode == "lifecycle" {
            super::native::verify_lifecycle();
            return;
        }
        if mode == "silent-client" {
            super::native::run_silent_client();
            return;
        }
        let _apartment = ComGuard::initialize().unwrap();
        let mut counts = (i32::MAX, 0);
        let mut retained: Option<IAudioSessionManager2> = None;
        let mut probe = (mode == "query").then(|| AudioSessionProbe::new().unwrap());
        for iteration in 0..=3_000 {
            TRACE.with(|trace| trace.set(iteration == 0));
            match mode.as_str() {
                "query" | "activation-query" => {
                    let snapshot = if mode == "query" {
                        probe.as_mut().unwrap().query(now_ms()).unwrap()
                    } else {
                        query_with_repeated_activation(now_ms()).unwrap()
                    };
                    assert_eq!(snapshot.probe_status, AudioProbeStatus::Ok);
                    let count = INVENTORY.with(Cell::get);
                    counts = (counts.0.min(count), counts.1.max(count));
                    drop(snapshot);
                }
                "device" => unsafe {
                    let enumerator: IMMDeviceEnumerator =
                        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).unwrap();
                    let device = enumerator
                        .GetDefaultAudioEndpoint(eRender, eMultimedia)
                        .unwrap();
                    drop(device);
                    drop(enumerator);
                },
                "manager" | "enumerator" | "retained-enumerator" => unsafe {
                    let manager = if let Some(manager) = retained.as_ref() {
                        manager.clone()
                    } else {
                        let enumerator: IMMDeviceEnumerator =
                            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).unwrap();
                        let device = enumerator
                            .GetDefaultAudioEndpoint(eRender, eMultimedia)
                            .unwrap();
                        device
                            .Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)
                            .unwrap()
                    };
                    if mode != "manager" {
                        let enumerator = manager.GetSessionEnumerator().unwrap();
                        let count = enumerator.GetCount().unwrap();
                        counts = (counts.0.min(count), counts.1.max(count));
                    }
                    if mode == "retained-enumerator" && retained.is_none() {
                        retained = Some(manager);
                    }
                },
                _ => (),
            }
            if iteration == 0 {
                MARKS.with(|values| {
                    println!(
                        "AUDIO_PHASES {}",
                        serde_json::to_string(&*values.borrow()).unwrap()
                    )
                });
            }
            if iteration % 250 == 0 {
                println!(
                    "AUDIO_RESOURCES {}",
                    serde_json::json!({
                        "mode": mode, "iteration": iteration,
                        "resource": current_process_resource_snapshot(),
                        "native_session_count_range": if counts.0 != i32::MAX { Some(counts) } else { None },
                    })
                );
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    fn query_with_repeated_activation(now_ms: i64) -> Result<AudioSnapshot, String> {
        mark("before-query");
        let _apartment = ComGuard::initialize()?;
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                    .map_err(|e| e.to_string())?;
            mark("after-device-enumerator");
            let device = enumerator
                .GetDefaultAudioEndpoint(eRender, eMultimedia)
                .map_err(|e| e.to_string())?;
            mark("after-default-endpoint");
            let manager = device
                .Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)
                .map_err(|e| e.to_string())?;
            mark("after-manager");
            let enumerator = manager.GetSessionEnumerator().map_err(|e| e.to_string())?;
            let count = enumerator.GetCount().map_err(|e| e.to_string())?;
            inventory(count);
            mark("after-session-enumerator");
            let controls = (0..count)
                .map(|index| {
                    enumerator
                        .GetSession(index)?
                        .cast::<IAudioSessionControl2>()
                })
                .collect::<windows::core::Result<Vec<_>>>()
                .map_err(|e| e.to_string())?;
            snapshot_from_sessions(now_ms, controls)
        }
    }
}
use crate::windows::foreground::{self, WindowInfo};
pub(super) use native::AudioSessionProbe;
use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicBool, Ordering},
};
use tokio::{
    task::spawn_blocking,
    time::{Duration, timeout},
};
use windows::Win32::Media::Audio::{AudioSessionStateActive, IAudioSessionControl2};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

const AUDIO_SESSION_QUERY_TIMEOUT_SECS: u64 = 2;
const AUDIO_SNAPSHOT_TTL_MS: i64 = 15_000;
const AUDIO_RECONCILE_INTERVAL_SECS: u64 = 10;
const AUDIO_SESSION_LIMIT: usize = 64;
const AUDIO_PROBE_LOG_THROTTLE_MS: i64 = 60_000;

static AUDIO_SIGNAL_SOURCE: OnceLock<(AudioSignalSourceState, super::sampling::SignalSampling)> =
    OnceLock::new();

#[derive(Debug)]
struct AudioSignalSourceState {
    snapshot: Mutex<AudioSnapshot>,
    probe_in_flight: Arc<AtomicBool>,
}

struct AudioProbeInFlightGuard {
    probe_in_flight: Arc<AtomicBool>,
}

pub fn start_signal_source(
    runtime: &tokio::runtime::Handle,
    paused: tokio::sync::watch::Receiver<bool>,
) {
    if AUDIO_SIGNAL_SOURCE
        .set((
            AudioSignalSourceState::new(),
            super::sampling::SignalSampling::new(paused),
        ))
        .is_ok()
    {
        let (state, sampling) = AUDIO_SIGNAL_SOURCE
            .get()
            .expect("signal source initialized");
        runtime.spawn(
            sampling.run(Duration::from_secs(AUDIO_RECONCILE_INTERVAL_SECS), || {
                state.reconcile_once()
            }),
        );
    }
}

pub async fn get_sustained_participation_signal(
    window: &WindowInfo,
) -> SustainedParticipationSignalSnapshot {
    if window.exe_name.trim().is_empty() {
        return SustainedParticipationSignalSnapshot::default();
    }

    let now_ms = now_ms();
    let Some((state, sampling)) = AUDIO_SIGNAL_SOURCE.get() else {
        return SustainedParticipationSignalSnapshot::default();
    };

    if !sampling.current() {
        return SustainedParticipationSignalSnapshot::default();
    }

    state.resolve_signal_for_window(window, now_ms)
}

impl AudioSignalSourceState {
    fn new() -> Self {
        Self {
            snapshot: Mutex::new(AudioSnapshot::unknown(now_ms(), AUDIO_SNAPSHOT_TTL_MS)),
            probe_in_flight: Arc::new(AtomicBool::new(false)),
        }
    }

    async fn reconcile_once(&self) {
        let started_at_ms = now_ms();
        if self.probe_in_flight.swap(true, Ordering::AcqRel) {
            self.replace_snapshot(self.unavailable_snapshot(AudioProbeStatus::BackingOff));
            return;
        }

        let probe_in_flight = self.probe_in_flight.clone();
        let query = spawn_blocking(move || {
            let _guard = AudioProbeInFlightGuard { probe_in_flight };
            query_audio_snapshot(started_at_ms)
        });

        let snapshot =
            match timeout(Duration::from_secs(AUDIO_SESSION_QUERY_TIMEOUT_SECS), query).await {
                Ok(Ok(Ok(snapshot))) => snapshot,
                Ok(Ok(Err(error))) => {
                    log_audio_probe_error(format!("failed to reconcile audio sessions: {error}"));
                    self.unavailable_snapshot(AudioProbeStatus::WindowsApiFailed)
                }
                Ok(Err(error)) => {
                    log_audio_probe_error(format!("audio session query task failed: {error}"));
                    self.unavailable_snapshot(AudioProbeStatus::WindowsApiFailed)
                }
                Err(_) => {
                    log_audio_probe_error(format!(
                        "timed out reconciling audio sessions after {}s",
                        AUDIO_SESSION_QUERY_TIMEOUT_SECS
                    ));
                    self.unavailable_snapshot(AudioProbeStatus::Timeout)
                }
            };

        self.replace_snapshot(snapshot);
    }

    fn unavailable_snapshot(&self, status: AudioProbeStatus) -> AudioSnapshot {
        let last_success_at_ms = self
            .snapshot
            .lock()
            .ok()
            .and_then(|snapshot| snapshot.last_success_at_ms);
        AudioSnapshot::probe_unavailable(
            now_ms(),
            AUDIO_SNAPSHOT_TTL_MS,
            status,
            last_success_at_ms,
        )
    }

    fn replace_snapshot(&self, snapshot: AudioSnapshot) {
        if let Ok(mut current) = self.snapshot.lock() {
            *current = snapshot;
        }
    }

    fn resolve_signal_for_window(
        &self,
        window: &WindowInfo,
        now_ms: i64,
    ) -> SustainedParticipationSignalSnapshot {
        let snapshot = match self.snapshot.lock() {
            Ok(snapshot) => snapshot.clone(),
            Err(_) => return SustainedParticipationSignalSnapshot::default(),
        };

        if snapshot.signal_state(now_ms) != AudioSignalState::Active {
            return SustainedParticipationSignalSnapshot::default();
        }

        let mut fallback_active: Option<SustainedParticipationSignalSnapshot> = None;
        for session in snapshot.sessions {
            let signal = session_fact_to_signal(&session);
            match evaluate_sustained_participation_signal(
                &window.exe_name,
                &window.process_path,
                &signal,
            )
            .match_result
            {
                SustainedParticipationSignalMatchResult::Matched => return signal,
                SustainedParticipationSignalMatchResult::IdentityMismatch
                | SustainedParticipationSignalMatchResult::Inactive => {
                    if fallback_active.is_none() {
                        fallback_active = Some(signal);
                    }
                }
                SustainedParticipationSignalMatchResult::Unavailable => {}
            }
        }

        fallback_active.unwrap_or_default()
    }
}

impl Drop for AudioProbeInFlightGuard {
    fn drop(&mut self) {
        self.probe_in_flight.store(false, Ordering::Release);
    }
}

fn query_audio_snapshot(now_ms: i64) -> Result<AudioSnapshot, String> {
    super::probe::audio(now_ms)
}

fn snapshot_from_sessions(
    now_ms: i64,
    controls: impl IntoIterator<Item = IAudioSessionControl2>,
) -> Result<AudioSnapshot, String> {
    let mut sessions = Vec::new();

    unsafe {
        for session in controls {
            let state = session
                .GetState()
                .map_err(|error| format!("reading audio session state failed: {error}"))?;
            if state != AudioSessionStateActive {
                continue;
            }

            let process_id = session
                .GetProcessId()
                .map_err(|error| format!("reading audio session process failed: {error}"))?;
            let process_exe_name = foreground::get_process_exe_name(process_id);
            let process_path = foreground::get_process_path(process_id);
            let source_identity =
                sustained_participation_app_identity(&process_exe_name, &process_path);

            sessions.push(AudioSessionFact {
                session_id: format!("{}:{}", process_id, process_exe_name.to_ascii_lowercase()),
                process_id,
                exe_name: process_exe_name,
                process_path: if process_path.trim().is_empty() {
                    None
                } else {
                    Some(process_path)
                },
                source_identity,
                state: AudioSignalState::Active,
                first_observed_at_ms: now_ms,
                last_observed_at_ms: now_ms,
            });

            if sessions.len() >= AUDIO_SESSION_LIMIT {
                break;
            }
        }
    }
    if sessions.is_empty() {
        return Ok(AudioSnapshot::empty_success(now_ms, AUDIO_SNAPSHOT_TTL_MS));
    }

    Ok(AudioSnapshot {
        generated_at_ms: now_ms,
        last_success_at_ms: Some(now_ms),
        last_error_at_ms: None,
        freshness_deadline_ms: now_ms.saturating_add(AUDIO_SNAPSHOT_TTL_MS),
        probe_status: AudioProbeStatus::Ok,
        sessions,
    })
}

fn session_fact_to_signal(session: &AudioSessionFact) -> SustainedParticipationSignalSnapshot {
    SustainedParticipationSignalSnapshot {
        is_available: true,
        is_active: session.state == AudioSignalState::Active,
        signal_source: Some(SustainedParticipationSignalSource::AudioSession),
        source_app_id: Some(session.exe_name.clone()),
        source_app_identity: session.source_identity,
        playback_type: None,
    }
}

fn log_audio_probe_error(message: String) {
    static LAST_LOGGED_AT_MS: OnceLock<Mutex<i64>> = OnceLock::new();
    let now_ms = now_ms();
    let last_logged_at_ms = LAST_LOGGED_AT_MS.get_or_init(|| Mutex::new(0));

    if let Ok(mut last_logged_at_ms) = last_logged_at_ms.lock() {
        if now_ms.saturating_sub(*last_logged_at_ms) < AUDIO_PROBE_LOG_THROTTLE_MS {
            return;
        }

        *last_logged_at_ms = now_ms;
    }

    eprintln!("[audio] {message}");
}

fn now_ms() -> i64 {
    crate::windows::clock::unix_timestamp_millis_i64()
}

pub(super) struct ComGuard;

impl ComGuard {
    pub(super) fn initialize() -> Result<Self, String> {
        let result = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if result.is_ok() {
            return Ok(Self);
        }

        Err(format!("initializing COM failed: {result}"))
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}
