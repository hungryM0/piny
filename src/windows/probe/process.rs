use super::protocol::{self, ProbeKind, Request, Response};
use std::os::windows::{
    io::{AsRawHandle, OwnedHandle},
    process::CommandExt,
};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
mod exit {
    use super::{Exchange, ProbeKind};
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;
    use std::sync::{Arc, Mutex, mpsc::SyncSender};
    use windows::Win32::{
        Foundation::{FILETIME, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::Threading::{GetExitCodeProcess, GetProcessTimes, WaitForSingleObject},
    };

    #[derive(Default)]
    struct ExitState {
        exit: Option<super::super::NativeProbeExit>,
        published: bool,
        termination_requested: bool,
    }

    pub(in super::super) struct ExitObserver {
        pub(super) child: Child,
        kind: ProbeKind,
        fault: Mutex<super::super::fault::FaultSlot>,
        pub(super) requests: Mutex<Option<SyncSender<Exchange>>>,
        state: Mutex<ExitState>,
    }

    impl ExitObserver {
        pub(super) fn new(
            child: Child,
            kind: ProbeKind,
            fault: super::super::fault::FaultSlot,
        ) -> Self {
            Self {
                child,
                kind,
                fault: Mutex::new(fault),
                requests: Mutex::new(None),
                state: Mutex::new(ExitState::default()),
            }
        }

        pub(super) fn register(self: &Arc<Self>) {
            let stats = &super::super::counters()[self.kind as usize];
            let mut current = stats
                .observer
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            *current = Some(self.clone());
            stats
                .process_id
                .store(self.child.id(), super::super::Ordering::Relaxed);
        }

        pub(in super::super) fn observe(&self) -> Result<bool, String> {
            #[cfg(debug_assertions)]
            super::pause_observation_for_test();
            let handle = HANDLE(self.child.as_raw_handle());
            match unsafe { WaitForSingleObject(handle, 0) } {
                WAIT_TIMEOUT => return Ok(false),
                WAIT_OBJECT_0 => {}
                _ => return Err("probe exit query failed".into()),
            }
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if state.exit.is_none() {
                let mut code = 0;
                unsafe { GetExitCodeProcess(handle, &mut code) }
                    .map_err(|_| "probe exit query failed")?;
                let (mut created, mut exited, mut kernel, mut user): (
                    FILETIME,
                    FILETIME,
                    FILETIME,
                    FILETIME,
                ) = Default::default();
                let times = unsafe {
                    GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user)
                }
                .is_ok();
                let filetime = |value: FILETIME| {
                    ((u64::from(value.dwHighDateTime) << 32) | u64::from(value.dwLowDateTime))
                        .to_string()
                };
                state.exit = Some(super::super::NativeProbeExit {
                    process_id: self.child.id(),
                    code,
                    observed_at_ms: crate::windows::clock::unix_timestamp_millis_u64(),
                    created_filetime: times.then(|| filetime(created)),
                    exited_filetime: times.then(|| filetime(exited)),
                    termination_requested: state.termination_requested,
                    cleanup_elapsed_ms: None,
                    fault: self
                        .fault
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .read_after_exit(self.child.id()),
                });
                self.close_requests();
            }
            self.publish(&mut state, false);
            Ok(true)
        }

        fn publish(&self, state: &mut ExitState, wait: bool) {
            let stats = &super::super::counters()[self.kind as usize];
            let current = if wait {
                stats.observer.lock().ok()
            } else {
                stats.observer.try_lock().ok()
            };
            let Some(current) = current else { return };
            if !current
                .as_ref()
                .is_some_and(|current| std::ptr::eq(current.as_ref(), self))
            {
                return;
            }
            stats.process_id.store(0, super::super::Ordering::Relaxed);
            stats
                .last_response_at
                .store(0, super::super::Ordering::Release);
            let last = if wait {
                stats.last_exit.lock().ok()
            } else {
                stats.last_exit.try_lock().ok()
            };
            let Some(mut last) = last else { return };
            let abnormal = if wait {
                stats.last_abnormal_exit.lock().ok()
            } else {
                stats.last_abnormal_exit.try_lock().ok()
            };
            let Some(mut abnormal) = abnormal else { return };
            if !state.published {
                *last = state.exit.clone();
                if state
                    .exit
                    .as_ref()
                    .is_some_and(super::super::NativeProbeExit::is_abnormal)
                {
                    *abnormal = state.exit.clone();
                }
                stats.exits.fetch_add(1, super::super::Ordering::Relaxed);
                state.published = true;
            }
            for target in [&mut *last, &mut *abnormal] {
                if let Some(target) = target.as_mut().filter(|exit| {
                    state.exit.as_ref().is_some_and(|fact| {
                        exit.process_id == fact.process_id
                            && exit.created_filetime == fact.created_filetime
                    })
                }) {
                    target.cleanup_elapsed_ms =
                        state.exit.as_ref().and_then(|exit| exit.cleanup_elapsed_ms);
                }
            }
        }

        pub(super) fn request_termination(&self) {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if state.exit.is_none() {
                state.termination_requested = true;
            }
        }

        pub(super) fn close_requests(&self) {
            self.requests
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .take();
        }

        pub(super) fn normal_exit(&self) -> bool {
            self.state
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .exit
                .as_ref()
                .is_some_and(|exit| exit.code == 0 && !exit.is_abnormal())
        }

        pub(super) fn record_cleanup(&self, elapsed_ms: u64) {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if let Some(exit) = &mut state.exit {
                exit.cleanup_elapsed_ms = Some(elapsed_ms);
            }
            self.publish(&mut state, true);
        }

        pub(super) fn unregister(&self) {
            let stats = &super::super::counters()[self.kind as usize];
            let mut current = stats
                .observer
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if current
                .as_ref()
                .is_some_and(|current| std::ptr::eq(current.as_ref(), self))
            {
                current.take();
            }
        }
    }
}
pub(super) use exit::ExitObserver;
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::Win32::{
    Foundation::HANDLE,
    System::{
        JobObjects::{AssignProcessToJobObject, TerminateJobObject},
        Threading::{CREATE_NO_WINDOW, TerminateProcess},
    },
};

struct Exchange {
    request: Request,
    reply: SyncSender<Result<Response, String>>,
}

pub(super) struct ProbeProcess {
    kind: ProbeKind,
    observer: Arc<ExitObserver>,
    job: OwnedHandle,
    io_thread: Option<JoinHandle<()>>,
    startup_error: Option<&'static str>,
}

impl ProbeProcess {
    pub(super) fn start(executable: &Path, kind: ProbeKind) -> Result<Self, String> {
        let mut process = Self::spawn_owned(executable, kind)?;
        process.startup_error = process.initialize().err();
        if process.startup_error.is_some() {
            let observer = Arc::get_mut(&mut process.observer).unwrap();
            observer.child.stdin.take();
            observer.child.stdout.take();
        }
        process.observer.register();
        Ok(process)
    }

    fn spawn_owned(executable: &Path, kind: ProbeKind) -> Result<Self, String> {
        let job = crate::windows::job::kill_on_close().map_err(|e| format!("probe {e}"))?;
        let fault = super::fault::FaultSlot::create()?;
        let child = Command::new(executable)
            .args(["--role", super::worker::ROLE, kind.argument()])
            .env(super::fault::ENVIRONMENT, fault.name())
            .creation_flags(CREATE_NO_WINDOW.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "probe process start failed")?;
        let process = Self {
            kind,
            observer: Arc::new(ExitObserver::new(child, kind, fault)),
            job,
            io_thread: None,
            startup_error: None,
        };
        Ok(process)
    }

    fn initialize(&mut self) -> Result<(), &'static str> {
        let observer =
            Arc::get_mut(&mut self.observer).ok_or("probe observer already published")?;
        unsafe {
            AssignProcessToJobObject(
                HANDLE(self.job.as_raw_handle()),
                HANDLE(observer.child.as_raw_handle()),
            )
        }
        .map_err(|_| "probe Job assignment failed")?;
        let mut input = observer
            .child
            .stdin
            .take()
            .ok_or("probe stdin unavailable")?;
        let mut output = observer
            .child
            .stdout
            .take()
            .ok_or("probe stdout unavailable")?;
        let (requests, receiver) = mpsc::sync_channel::<Exchange>(1);
        let io_thread = std::thread::Builder::new()
            .name(format!("piny-probe-{}", self.kind.argument()))
            .spawn(move || {
                while let Ok(exchange) = receiver.recv() {
                    let result = protocol::write_frame(
                        &mut input,
                        &exchange.request,
                        protocol::REQUEST_LIMIT,
                    )
                    .and_then(|_| protocol::read_frame(&mut output, protocol::RESPONSE_LIMIT));
                    let failed = result.is_err();
                    let _ = exchange.reply.send(result);
                    if failed {
                        break;
                    }
                }
            })
            .map_err(|_| "probe IO thread start failed")?;
        *observer
            .requests
            .get_mut()
            .unwrap_or_else(|error| error.into_inner()) = Some(requests);
        self.io_thread = Some(io_thread);
        Ok(())
    }

    pub(super) fn request(
        &self,
        request: Request,
    ) -> Result<Receiver<Result<Response, String>>, String> {
        if let Some(error) = self.startup_error {
            return Err(error.into());
        }
        let (reply, receiver) = mpsc::sync_channel(1);
        self.observer
            .requests
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .as_ref()
            .ok_or("probe is stopping")?
            .try_send(Exchange { request, reply })
            .map_err(|_| "probe pipe busy or closed".to_owned())?;
        Ok(receiver)
    }

    #[cfg(debug_assertions)]
    pub(super) fn id(&self) -> u32 {
        self.observer.child.id()
    }

    pub(super) fn observe_exit(&mut self) -> Result<bool, String> {
        self.observer.observe()
    }

    pub(super) fn finish(&mut self, budget: Duration) -> bool {
        let started = Instant::now();
        self.observer.close_requests();
        loop {
            if matches!(self.observe_exit(), Ok(true))
                && self.io_thread.as_ref().is_none_or(JoinHandle::is_finished)
            {
                if let Some(thread) = self.io_thread.take() {
                    let _ = thread.join();
                }
                self.observer
                    .record_cleanup(started.elapsed().as_millis() as u64);
                return self.observer.normal_exit();
            }
            if started.elapsed() >= budget {
                return false;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    pub(super) fn stop(&mut self, budget: Duration) -> bool {
        let started = Instant::now();
        let deadline = started + budget;
        let already_exited = matches!(self.observe_exit(), Ok(true));
        if !already_exited {
            self.observer.request_termination();
        }
        self.observer.close_requests();
        if !already_exited {
            unsafe {
                let _ = TerminateJobObject(HANDLE(self.job.as_raw_handle()), 1);
            }
            unsafe {
                let _ = TerminateProcess(HANDLE(self.observer.child.as_raw_handle()), 1);
            }
        }
        loop {
            let child_exited = matches!(self.observe_exit(), Ok(true));
            let io_exited = self.io_thread.as_ref().is_none_or(JoinHandle::is_finished);
            if child_exited && io_exited {
                if let Some(thread) = self.io_thread.take() {
                    let _ = thread.join();
                }
                self.observer
                    .record_cleanup(started.elapsed().as_millis() as u64);
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

#[cfg(debug_assertions)]
thread_local! {
    static OBSERVATION_GATE: std::cell::RefCell<Option<(SyncSender<()>, Receiver<()>)>> = const { std::cell::RefCell::new(None) };
}

#[cfg(debug_assertions)]
pub(super) fn gate_next_observation(entered: SyncSender<()>, resume: Receiver<()>) {
    OBSERVATION_GATE.with(|gate| *gate.borrow_mut() = Some((entered, resume)));
}

#[cfg(debug_assertions)]
fn pause_observation_for_test() {
    OBSERVATION_GATE.with(|gate| {
        if let Some((entered, resume)) = gate.borrow_mut().take() {
            entered.send(()).unwrap();
            resume.recv_timeout(Duration::from_secs(10)).unwrap();
        }
    });
}

#[cfg(debug_assertions)]
pub(super) fn verify_partial_startup(executable: &Path) -> Result<(), String> {
    for invalid_job in [true, false] {
        let mut process = ProbeProcess::spawn_owned(executable, ProbeKind::Name)?;
        if invalid_job {
            process.job = std::fs::File::open(executable)
                .map_err(|error| error.to_string())?
                .into();
        } else {
            drop(
                Arc::get_mut(&mut process.observer)
                    .unwrap()
                    .child
                    .stdout
                    .take(),
            );
        }
        process.startup_error = process.initialize().err();
        assert_eq!(
            process.startup_error,
            Some(if invalid_job {
                "probe Job assignment failed"
            } else {
                "probe stdout unavailable"
            })
        );
        assert!(
            process
                .request(Request {
                    version: protocol::VERSION,
                    build: protocol::BUILD.into(),
                    id: 1,
                    body: protocol::RequestBody::Test(protocol::TestAction::Echo(1)),
                })
                .is_err()
        );
        assert!(
            process.stop(super::CLEANUP_BUDGET),
            "partial startup left a process or IO thread"
        );
    }
    Ok(())
}

impl Drop for ProbeProcess {
    fn drop(&mut self) {
        self.observer.close_requests();
        unsafe {
            let _ = TerminateJobObject(HANDLE(self.job.as_raw_handle()), 1);
        }
        unsafe {
            let _ = TerminateProcess(HANDLE(self.observer.child.as_raw_handle()), 1);
        }
        self.observer.unregister();
    }
}
