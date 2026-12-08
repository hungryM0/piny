mod accounting;

use self::accounting::{Accounting, Observation, MAX_SAMPLE_GAP_MS};
use super::sustained_participation::{
    load_sustained_participation_signals, resolve_tracking_status_with_runtime,
    SustainedParticipationRuntimeState, SustainedParticipationStatusInput,
};
use super::window_polling::poll_active_window_with_timeout;
use crate::domain::tracking::{
    is_trackable_window, resolve_app_override_executable, SustainedParticipationState,
    WindowTrackingCandidate,
};
use crate::platform::windows::{audio, foreground::WindowInfo, media};
use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::runtime::Runtime;
use tokio::sync::{oneshot, watch};
use tokio::task::JoinHandle;

const MIN_MEDIA_TIMEOUT_SECS: u64 = 900;
const MAX_APP_LABEL_BYTES: usize = 255;

pub struct ExporterSettings {
    pub idle_timeout_secs: u64,
    pub anonymous_apps: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ActivityState {
    #[default]
    Waiting,
    Active,
    Anonymous,
    Inactive,
    Unavailable,
}

pub struct MetricsSnapshot {
    pub app_seconds: BTreeMap<String, f64>,
    pub anonymous_seconds: f64,
    pub other_seconds: f64,
    pub state: ActivityState,
    pub last_successful_sample_unix_seconds: Option<f64>,
}

pub struct Exporter<'runtime> {
    runtime: &'runtime Runtime,
    control: ExporterControl,
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

#[derive(Clone)]
pub struct ExporterControl {
    collector: Arc<Mutex<Collector>>,
    pause_signals: watch::Sender<bool>,
}

#[derive(Default)]
struct Collector {
    accounting: Accounting,
    generation: u64,
    locked: bool,
    suspended: bool,
    stopped: bool,
    last_sample_at: Option<Instant>,
}

impl<'runtime> Exporter<'runtime> {
    pub fn start(runtime: &'runtime Runtime, settings: ExporterSettings) -> Result<Self, String> {
        let idle_timeout_secs = settings.idle_timeout_secs;
        if !(1..=3600).contains(&idle_timeout_secs) {
            return Err("空闲超时必须为 1 至 3600 秒".into());
        }
        let anonymous_apps = settings
            .anonymous_apps
            .iter()
            .map(|app| {
                app_label(app).ok_or_else(|| "匿名应用必须使用有效的可执行文件名".to_owned())
            })
            .collect::<Result<HashSet<_>, _>>()?;
        let (pause_signals, paused) = watch::channel(false);
        let (stop, stopped) = oneshot::channel();
        let control = ExporterControl {
            collector: Arc::new(Mutex::new(Collector::default())),
            pause_signals,
        };
        let collector = control.clone();
        audio::start_signal_source(runtime.handle(), paused.clone());
        media::start_signal_source(runtime.handle(), paused);
        let task = runtime.spawn(async move {
            tokio::select! {
                _ = stopped => (),
                _ = collect(&collector, idle_timeout_secs, &anonymous_apps) => (),
            }
            let mut state = collector.lock();
            state.stopped = true;
            state.accounting.interrupt(ActivityState::Inactive);
            collector.pause_signals.send_replace(true);
        });
        Ok(Self {
            runtime,
            control,
            stop,
            task,
        })
    }

    pub fn control(&self) -> ExporterControl {
        self.control.clone()
    }

    pub fn shutdown(self) -> Result<(), String> {
        let _ = self.stop.send(());
        self.runtime
            .block_on(self.task)
            .map_err(|error| format!("活动采集任务失败: {error}"))
    }
}

impl ExporterControl {
    pub fn snapshot(&self) -> MetricsSnapshot {
        let collector = self.lock();
        let mut snapshot = collector.accounting.snapshot();
        if !collector.paused()
            && !collector.stopped
            && snapshot.state != ActivityState::Waiting
            && collector
                .last_sample_at
                .is_some_and(|sample| sample.elapsed() > Duration::from_millis(MAX_SAMPLE_GAP_MS))
        {
            snapshot.state = ActivityState::Unavailable;
        }
        snapshot
    }

    pub fn power(&self, event: &str) {
        let mut collector = self.lock();
        if collector.stopped {
            return;
        }
        let was_paused = collector.paused();
        match event {
            "lock" if !collector.locked => collector.locked = true,
            "unlock" if collector.locked => collector.locked = false,
            "suspend" if !collector.suspended => collector.suspended = true,
            "resume" if collector.suspended => collector.suspended = false,
            _ => return,
        }
        collector.generation = collector.generation.wrapping_add(1);
        let paused = collector.paused();
        collector.accounting.interrupt(if paused {
            ActivityState::Inactive
        } else {
            ActivityState::Waiting
        });
        if paused != was_paused {
            self.pause_signals.send_replace(paused);
        }
    }

    fn lock(&self) -> MutexGuard<'_, Collector> {
        self.collector
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }
}

impl Collector {
    fn paused(&self) -> bool {
        self.locked || self.suspended
    }
}

async fn collect(
    control: &ExporterControl,
    idle_timeout_secs: u64,
    anonymous_apps: &HashSet<String>,
) {
    let mut media_state = SustainedParticipationRuntimeState::default();
    let mut previous_generation = None;
    let media_timeout_secs = idle_timeout_secs.max(MIN_MEDIA_TIMEOUT_SECS);
    let clock = Instant::now();
    loop {
        let generation = {
            let collector = control.lock();
            (!collector.paused()).then_some(collector.generation)
        };
        if let Some(generation) = generation {
            if previous_generation != Some(generation) {
                media_state = SustainedParticipationRuntimeState::default();
            }
            previous_generation = Some(generation);
            let sampled_at = Instant::now();
            let unix_ms = crate::platform::clock::unix_timestamp_millis_i64();
            let outcome = poll_active_window_with_timeout().await;
            if outcome.is_successful_sample() {
                let now_ms = sampled_at.duration_since(clock).as_millis() as u64;
                let (system_media_signal, audio_signal) =
                    load_sustained_participation_signals(&outcome.window, false).await;
                let mut collector = control.lock();
                if collector.generation == generation {
                    if collector.accounting.is_discontinuous(now_ms) {
                        media_state = SustainedParticipationRuntimeState::default();
                    }
                    let window = &outcome.window;
                    let afk = u64::from(window.idle_time_ms) > idle_timeout_secs * 1000;
                    let (status, next_state) =
                        resolve_tracking_status_with_runtime(SustainedParticipationStatusInput {
                            exe_name: &window.exe_name,
                            process_path: &window.process_path,
                            idle_time_ms: window.idle_time_ms,
                            is_afk: afk,
                            continuity_window_secs: idle_timeout_secs,
                            sustained_participation_secs: media_timeout_secs,
                            tracking_paused: false,
                            now_ms: now_ms as i64,
                            previous_state: &media_state,
                            system_media_signal: &system_media_signal,
                            audio_signal: &audio_signal,
                        });
                    let trackable = is_trackable_window(Some(candidate(window)));
                    let identity = trackable.then(|| app_label(&window.exe_name)).flatten();
                    let anonymous = identity
                        .as_ref()
                        .is_some_and(|key| anonymous_apps.contains(key));
                    let last_input_ms = now_ms.saturating_sub(u64::from(window.idle_time_ms));
                    collector.accounting.observe(Observation {
                        now_ms,
                        unix_ms,
                        last_input_ms,
                        identity,
                        anonymous,
                        active: trackable && status.is_tracking_active,
                        afk,
                        sustained: trackable && status.sustained_participation_active,
                        media_deadline_ms: (status.sustained_participation_state
                            == SustainedParticipationState::Expired)
                            .then(|| last_input_ms.saturating_add(media_timeout_secs * 1000)),
                    });
                    collector.last_sample_at = Some(sampled_at);
                    media_state = if trackable {
                        next_state
                    } else {
                        SustainedParticipationRuntimeState::default()
                    };
                }
            } else {
                media_state = SustainedParticipationRuntimeState::default();
                let mut collector = control.lock();
                if collector.generation == generation {
                    collector.accounting.interrupt(ActivityState::Unavailable);
                }
            }
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

fn candidate(window: &WindowInfo) -> WindowTrackingCandidate<'_> {
    WindowTrackingCandidate::from_window_fields(
        &window.exe_name,
        &window.title,
        &window.window_class,
        false,
    )
}

fn app_label(name: &str) -> Option<String> {
    if name.chars().any(char::is_control) {
        return None;
    }
    let name = name.trim();
    if name.is_empty()
        || name.contains(['\\', '/', ':', '"', '<', '>', '|', '?', '*'])
        || matches!(name, "." | "..")
    {
        return None;
    }
    resolve_app_override_executable(&name.to_lowercase())
        .filter(|label| label.len() <= MAX_APP_LABEL_BYTES)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_apply_app_aliases_and_reject_paths_and_control_characters() {
        assert_eq!(
            app_label("SteamWebHelper.EXE").as_deref(),
            Some("steam.exe")
        );
        assert_eq!(app_label("ÖFFNEN.EXE").as_deref(), Some("öffnen.exe"));
        assert_eq!(app_label("Notepad").as_deref(), Some("notepad.exe"));
        for invalid in ["", " ", "..", r"C:\Private\editor.exe", "editor.exe\n"] {
            assert_eq!(app_label(invalid), None);
        }
        assert_eq!(app_label(&"x".repeat(MAX_APP_LABEL_BYTES)), None);
    }

    #[test]
    fn refuses_invalid_settings_before_starting_sampler() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        assert!(Exporter::start(
            &runtime,
            ExporterSettings {
                idle_timeout_secs: 0,
                anonymous_apps: Vec::new(),
            }
        )
        .is_err());
        assert!(Exporter::start(
            &runtime,
            ExporterSettings {
                idle_timeout_secs: 900,
                anonymous_apps: vec![r"C:\Private\editor.exe".to_owned()],
            }
        )
        .is_err());
    }

    #[test]
    fn power_events_hold_sampling_until_both_lock_and_sleep_clear() {
        let control = ExporterControl {
            collector: Arc::new(Mutex::new(Collector::default())),
            pause_signals: watch::channel(false).0,
        };
        let mut paused = control.pause_signals.subscribe();
        assert_eq!(control.snapshot().state, ActivityState::Waiting);
        control.power("lock");
        assert_eq!(control.snapshot().state, ActivityState::Inactive);
        assert!(*paused.borrow_and_update());
        control.power("suspend");
        control.power("unlock");
        assert_eq!(control.snapshot().state, ActivityState::Inactive);
        assert!(!paused.has_changed().unwrap());
        control.power("resume");
        assert_eq!(control.snapshot().state, ActivityState::Waiting);
        assert!(paused.has_changed().unwrap());
        assert!(!*paused.borrow());
    }

    #[test]
    fn an_old_inactive_sample_is_unavailable_while_an_intentional_pause_is_inactive() {
        let control = ExporterControl {
            collector: Arc::new(Mutex::new(Collector::default())),
            pause_signals: watch::channel(false).0,
        };
        {
            let mut collector = control.lock();
            collector.accounting.interrupt(ActivityState::Inactive);
            collector.last_sample_at = Instant::now().checked_sub(Duration::from_secs(9));
        }
        assert_eq!(control.snapshot().state, ActivityState::Unavailable);
        control.power("lock");
        assert_eq!(control.snapshot().state, ActivityState::Inactive);
        control.power("unlock");
        assert_eq!(control.snapshot().state, ActivityState::Waiting);
    }
}
