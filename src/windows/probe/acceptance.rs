use super::*;
use protocol::{RequestBody, TestAction};
mod diagnostics {
    use super::*;

    pub(super) fn verify_diagnostic_admission(executable: &std::path::Path) -> Result<(), String> {
        let kind = ProbeKind::Foreground;
        let _: u64 = lanes()[kind as usize].lock().unwrap().call(
            executable,
            kind,
            RequestBody::Test(TestAction::Echo(1)),
            Duration::from_secs(10),
        )?;
        let rejected = counters()[kind as usize].rejected.load(Ordering::Relaxed);
        let (entered, observing) = std::sync::mpsc::sync_channel(1);
        let (resume, resumed) = std::sync::mpsc::sync_channel(1);
        let observer = std::thread::spawn(move || {
            process::gate_next_observation(entered, resumed);
            diagnostics()
        });
        observing.recv_timeout(Duration::from_secs(10)).unwrap();
        let response: Result<u64, _> = call(kind, RequestBody::Test(TestAction::Echo(2)));
        resume.send(()).unwrap();
        observer.join().unwrap();
        let mut lane = lanes()[kind as usize].lock().unwrap();
        assert!(lane.process.as_mut().unwrap().stop(CLEANUP_BUDGET));
        lane.process = None;
        assert_eq!(
            response?, 2,
            "diagnostics must not consume foreground admission"
        );
        assert_eq!(
            counters()[kind as usize].rejected.load(Ordering::Relaxed),
            rejected
        );
        println!("NATIVE_DIAGNOSTIC_ADMISSION concurrent_foreground=true rejected_delta=0");
        drop(lane);
        verify_observer_generation(executable)?;
        Ok(())
    }

    fn verify_observer_generation(executable: &std::path::Path) -> Result<(), String> {
        let kind = ProbeKind::Foreground;
        let _: u64 = lanes()[kind as usize].lock().unwrap().call(
            executable,
            kind,
            RequestBody::Test(TestAction::Echo(3)),
            CALL_BUDGET,
        )?;
        let (entered, observing) = std::sync::mpsc::sync_channel(1);
        let (resume, resumed) = std::sync::mpsc::sync_channel(1);
        let observer = std::thread::spawn(move || {
            process::gate_next_observation(entered, resumed);
            super::super::diagnostics()
        });
        observing.recv_timeout(Duration::from_secs(10)).unwrap();
        let mut lane = lanes()[kind as usize].lock().unwrap();
        assert!(lane.process.as_mut().unwrap().stop(CLEANUP_BUDGET));
        lane.process = None;
        let _: u64 = lane.call(
            executable,
            kind,
            RequestBody::Test(TestAction::Echo(4)),
            CALL_BUDGET,
        )?;
        let pid = lane.process.as_ref().unwrap().id();
        let exits = counters()[kind as usize].exits.load(Ordering::Relaxed);
        resume.send(()).unwrap();
        let result = observer
            .join()
            .unwrap()
            .into_iter()
            .find(|value| value.kind == "foreground")
            .unwrap();
        assert_eq!(
            result.process_id, pid,
            "an old observer must not clear the replacement identity"
        );
        assert_eq!(
            result.exits, exits,
            "an old observer must not duplicate the exit"
        );
        assert!(result.last_response_age_ms.is_some());
        assert!(result.caches.is_some());
        assert!(lane.process.as_mut().unwrap().stop(CLEANUP_BUDGET));
        lane.process = None;
        println!(
            "NATIVE_DIAGNOSTIC_GENERATION delayed_old_observer=true replacement_preserved=true"
        );
        Ok(())
    }
}
mod shell {
    use super::*;

    pub(super) fn verify_exception_context(executable: &std::path::Path) -> Result<(), String> {
        for idle in [false, true] {
            let mut process = ProbeProcess::start(executable, ProbeKind::Icon)?;
            let reply = process.request(Request {
                version: protocol::VERSION,
                build: protocol::BUILD.into(),
                id: 71,
                body: RequestBody::Test(if idle {
                    TestAction::IdleAccessViolation
                } else {
                    TestAction::AccessViolation
                }),
            })?;
            let response = reply
                .recv_timeout(Duration::from_secs(3))
                .map_err(|e| e.to_string())?;
            assert_eq!(response.is_ok(), idle);
            let deadline = Instant::now() + Duration::from_secs(3);
            while !process.observe_exit()? && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(2));
            }
            assert!(process.observe_exit()?);
            let exit = counters()[ProbeKind::Icon as usize]
                .last_exit
                .lock()
                .unwrap()
                .clone()
                .unwrap();
            let fault = exit.fault.as_ref().expect("real native exception context");
            assert_eq!(exit.code, 0xc0000005);
            assert_eq!(fault.code, exit.code);
            assert_eq!(fault.process_id, process.id());
            assert_eq!(fault.request_id, "71");
            assert_eq!(
                fault.phase,
                if idle {
                    "waiting-for-request"
                } else {
                    "executing-request"
                }
            );
            assert_eq!(
                fault.parameters[0], "0x0",
                "fixture must fault on a native read"
            );
            assert_ne!(fault.parameters[1], "0x0");
            assert_ne!(fault.instruction_pointer, "0x0");
            assert_ne!(fault.stack_pointer, "0x0");
            assert!(
                fault
                    .image_path
                    .as_ref()
                    .unwrap()
                    .to_ascii_lowercase()
                    .ends_with("\\ntdll.dll")
            );
            assert!(!exit.termination_requested);
            assert!(process.stop(CLEANUP_BUDGET));
            println!(
                "NATIVE_EXCEPTION_CONTEXT idle={idle} {}",
                serde_json::to_string(&exit).unwrap()
            );
        }
        let mut stalled = Lane::default();
        let result: Result<bool, _> = stalled.call(
            executable,
            ProbeKind::Icon,
            RequestBody::Test(TestAction::StalledAccessViolation),
            CALL_BUDGET,
        );
        assert_eq!(result.unwrap_err(), "probe deadline exceeded");
        assert!(stalled.process.is_none());
        let exit = counters()[ProbeKind::Icon as usize]
            .last_abnormal_exit
            .lock()
            .unwrap()
            .clone()
            .unwrap();
        assert!(exit.termination_requested);
        assert_eq!(exit.fault.as_ref().unwrap().code, 0xc0000005);
        assert_eq!(exit.fault.as_ref().unwrap().process_id, exit.process_id);
        println!(
            "NATIVE_EXCEPTION_AFTER_CLEANUP {}",
            serde_json::to_string(&exit).unwrap()
        );
        Ok(())
    }

    pub(super) fn verify_shell_lifetime(executable: &std::path::Path) -> Result<(), String> {
        const SETTINGS: &str =
            "windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel";
        let mut lane = Lane::default();
        let mut last_exit = None;
        let mut timings = Vec::new();
        for index in 0..80 {
            let missing = index % 4 == 3;
            let icon = index % 4 != 2;
            let started = Instant::now();
            let value: Option<String> = lane.call(
                executable,
                ProbeKind::Icon,
                RequestBody::Test(TestAction::ShellUncached {
                    app_user_model_id: if missing {
                        "Piny.Missing!Test"
                    } else {
                        SETTINGS
                    }
                    .into(),
                    icon,
                }),
                CALL_BUDGET,
            )?;
            timings.push(started.elapsed().as_millis());
            assert_eq!(value.is_some(), !missing);
            let shell = counters()[ProbeKind::Icon as usize]
                .shell
                .lock()
                .unwrap()
                .clone()
                .unwrap();
            assert_eq!(shell.requests, index + 1);
            assert_eq!(shell.failed, 0);
            let exit = shell.last_exit.unwrap();
            assert_eq!(exit.code, 0);
            assert!(!exit.termination_requested);
            assert!(exit.fault.is_none());
            assert_ne!(Some(exit.created_filetime.clone()), last_exit);
            last_exit = Some(exit.created_filetime);
            if index % 10 == 9 {
                let resource: serde_json::Value = lane.call(
                    executable,
                    ProbeKind::Icon,
                    RequestBody::Test(TestAction::ResourceSnapshot),
                    CALL_BUDGET,
                )?;
                println!(
                    "SHELL_OWNER_RESOURCES calls={} {}",
                    index + 1,
                    serde_json::to_string(&resource).unwrap()
                );
                assert!(resource["gdi_objects"].as_u64().unwrap() <= 4);
            }
        }
        for iteration in 0..2 {
            let value: Option<String> = lane.call(
                executable,
                ProbeKind::Icon,
                RequestBody::Icon(IconRequest {
                    process_id: 0,
                    process_path: String::new(),
                    exe_name: String::new(),
                    app_user_model_id: SETTINGS.into(),
                    window_class: String::new(),
                    root_owner_hwnd: String::new(),
                    hwnd: String::new(),
                }),
                CALL_BUDGET,
            )?;
            assert!(value.is_some());
            let shell = counters()[ProbeKind::Icon as usize]
                .shell
                .lock()
                .unwrap()
                .clone()
                .unwrap();
            assert_eq!(
                shell.requests, 81,
                "cache hit {iteration} must not create a Shell process"
            );
        }
        assert!(lane.process.as_mut().unwrap().stop(CLEANUP_BUDGET));
        println!(
            "SHELL_OWNER_TIMINGS_MS {}",
            serde_json::to_string(&timings).unwrap()
        );
        let mut recovery = Lane::default();
        let faulted: bool = recovery.call(
            executable,
            ProbeKind::Icon,
            RequestBody::Test(TestAction::ShellAccessViolation),
            CALL_BUDGET,
        )?;
        assert!(faulted);
        let fault_summary = counters()[ProbeKind::Icon as usize]
            .shell
            .lock()
            .unwrap()
            .clone()
            .unwrap();
        println!(
            "SHELL_EXCEPTION_BEFORE_RECOVERY {}",
            serde_json::to_string(&fault_summary).unwrap()
        );
        let original = fault_summary.last_abnormal_exit.unwrap();
        assert_eq!(original.fault.as_ref().unwrap().code, 0xc0000005);
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            let value: Option<String> = recovery.call(
                executable,
                ProbeKind::Icon,
                RequestBody::Test(TestAction::ShellUncached {
                    app_user_model_id: SETTINGS.into(),
                    icon: true,
                }),
                CALL_BUDGET,
            )?;
            if value.is_some() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "Shell did not recover after its cooldown"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        let shell = counters()[ProbeKind::Icon as usize]
            .shell
            .lock()
            .unwrap()
            .clone()
            .unwrap();
        assert_eq!(shell.last_exit.as_ref().unwrap().code, 0);
        let retained = shell.last_abnormal_exit.as_ref().unwrap();
        assert_eq!(retained.created_filetime, original.created_filetime);
        assert_eq!(retained.fault.as_ref().unwrap().code, 0xc0000005);
        assert!(recovery.process.as_mut().unwrap().stop(CLEANUP_BUDGET));
        println!(
            "SHELL_EXCEPTION_RECOVERY {}",
            serde_json::to_string(&shell).unwrap()
        );
        Ok(())
    }
}
use diagnostics::verify_diagnostic_admission;
use shell::{verify_exception_context, verify_shell_lifetime};

pub fn extract_icon(executable: &std::path::Path, path: &str, package: &str) -> Option<String> {
    let mut lane = Lane::default();
    let result = lane.call(
        executable,
        ProbeKind::Icon,
        RequestBody::Icon(IconRequest {
            process_id: 0,
            process_path: path.into(),
            exe_name: "refresh-native-fixture.exe".into(),
            app_user_model_id: package.into(),
            window_class: String::new(),
            root_owner_hwnd: String::new(),
            hwnd: String::new(),
        }),
        Duration::from_secs(10),
    );
    if let Some(process) = lane.process.as_mut() {
        assert!(process.stop(CLEANUP_BUDGET));
    }
    result.expect("native icon response")
}

pub fn verify(executable: &std::path::Path) -> Result<(), String> {
    for (version, build) in [
        (protocol::VERSION + 1, protocol::BUILD),
        (protocol::VERSION, "different-release"),
    ] {
        let mut peer = ProbeProcess::start(executable, ProbeKind::Name)?;
        let reply = peer
            .request(Request {
                version,
                build: build.into(),
                id: 1,
                body: RequestBody::Test(TestAction::Echo(42)),
            })?
            .recv_timeout(Duration::from_secs(3))
            .map_err(|e| e.to_string())?;
        assert!(
            reply.is_err(),
            "an incompatible probe must exit before sampling"
        );
        assert!(peer.stop(CLEANUP_BUDGET));
    }
    verify_diagnostic_admission(executable)?;
    verify_exception_context(executable)?;
    verify_shell_lifetime(executable)?;
    verify_idle_exit_recovery(executable)?;
    process::verify_partial_startup(executable)?;
    verify_executable_paths(executable)?;
    verify_parent_crash(executable)?;
    verify_timeout_cpu_boundary(executable)?;
    verify_independent_fault_domains(executable)?;
    verify_audio_apartment(executable)?;
    verify_media_resources(executable)?;
    let mut lane = Lane::default();
    let value: u64 = lane.call(
        executable,
        ProbeKind::Name,
        RequestBody::Test(TestAction::Echo(7)),
        Duration::from_secs(10),
    )?;
    assert_eq!(value, 7);
    let initial_pid = lane.process.as_ref().unwrap().id();
    for value in 0..100 {
        let received: u64 = lane.call(
            executable,
            ProbeKind::Name,
            RequestBody::Test(TestAction::Echo(value)),
            Duration::from_secs(2),
        )?;
        assert_eq!(received, value);
        assert_eq!(lane.process.as_ref().unwrap().id(), initial_pid);
    }
    let started = Instant::now();
    let result: Result<u64, _> = lane.call(
        executable,
        ProbeKind::Name,
        RequestBody::Test(TestAction::Busy),
        Duration::from_millis(100),
    );
    assert!(result.is_err());
    assert!(started.elapsed() < Duration::from_secs(6));
    assert!(
        lane.process.is_none(),
        "hot process must actually exit before slot release"
    );
    assert!(!lane.retired);
    let mut other = Lane::default();
    let value: u64 = other.call(
        executable,
        ProbeKind::Foreground,
        RequestBody::Test(TestAction::Echo(9)),
        Duration::from_secs(10),
    )?;
    assert_eq!(value, 9);
    let result: Result<u64, _> = lane.call(
        executable,
        ProbeKind::Name,
        RequestBody::Test(TestAction::Echo(10)),
        Duration::from_secs(2),
    );
    assert_eq!(result.unwrap_err(), "probe cooling down");
    lane.retry_after = None;
    let value: u64 = lane.call(
        executable,
        ProbeKind::Name,
        RequestBody::Test(TestAction::Echo(11)),
        Duration::from_secs(10),
    )?;
    assert_eq!(value, 11);
    assert_eq!(lane.failures, 0);
    assert!(lane.retry_after.is_none());
    for action in [TestAction::Crash, TestAction::Malformed] {
        let result: Result<u64, _> = lane.call(
            executable,
            ProbeKind::Name,
            RequestBody::Test(action),
            Duration::from_secs(2),
        );
        assert!(result.is_err());
        assert!(lane.process.is_none());
        assert!(!lane.retired);
        lane.retry_after = None;
    }
    if let Some(process) = other.process.as_mut() {
        assert!(process.stop(CLEANUP_BUDGET));
    }
    drop(other);
    let before = super::super::resource::current_process_resource_snapshot();
    for cycle in 0..100 {
        lane.retry_after = None;
        let echoed: u64 = lane.call(
            executable,
            ProbeKind::Name,
            RequestBody::Test(TestAction::Echo(cycle)),
            Duration::from_secs(10),
        )?;
        assert_eq!(echoed, cycle);
        let action = match cycle % 5 {
            0 => TestAction::Busy,
            1 => TestAction::Crash,
            2 => TestAction::Malformed,
            3 => TestAction::WrongResponse,
            _ => TestAction::PartialResponse,
        };
        let result: Result<u64, _> = lane.call(
            executable,
            ProbeKind::Name,
            RequestBody::Test(action),
            Duration::from_millis(50),
        );
        assert!(result.is_err());
        assert!(
            lane.process.is_none(),
            "cycle {cycle}: process or IO thread not reaped"
        );
        assert!(!lane.retired);
    }
    let after = super::super::resource::current_process_resource_snapshot();
    assert!(
        after.handle_count.expect("handle count") <= before.handle_count.expect("handle count") + 4,
        "handle growth: {before:?} -> {after:?}"
    );
    assert!(
        after.thread_count.expect("thread count") <= before.thread_count.expect("thread count") + 1,
        "thread growth: {before:?} -> {after:?}"
    );
    println!("NATIVE_PROBE_CYCLES count=100 before={before:?} after={after:?}");
    Ok(())
}

fn verify_idle_exit_recovery(executable: &std::path::Path) -> Result<(), String> {
    use windows::Win32::{
        Foundation::WAIT_OBJECT_0,
        System::Threading::{
            OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess,
            WaitForSingleObject,
        },
    };
    for (exit_code, observe_first) in [(0xc0000005_u32, true), (17, false)] {
        let kind = ProbeKind::Icon;
        let mut lane = lanes()[kind as usize].lock().unwrap();
        let _: u64 = lane.call(
            executable,
            kind,
            RequestBody::Test(TestAction::Echo(1)),
            Duration::from_secs(10),
        )?;
        let pid = lane.process.as_ref().unwrap().id();
        let handle = super::super::handles::OwnedHandle::new(unsafe {
            OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, false, pid)
                .map_err(|error| error.to_string())?
        })
        .unwrap();
        unsafe { TerminateProcess(handle.raw(), exit_code) }.map_err(|error| error.to_string())?;
        assert_eq!(
            unsafe { WaitForSingleObject(handle.raw(), 3_000) },
            WAIT_OBJECT_0
        );
        if observe_first {
            let diagnostic = diagnostics()
                .into_iter()
                .find(|value| value.kind == "icon")
                .unwrap();
            assert_eq!(
                diagnostic.process_id, 0,
                "idle exit must not report a cached live PID"
            );
            assert!(diagnostic.caches.is_none());
            assert!(diagnostic.last_response_age_ms.is_none());
            let exit = diagnostic.last_exit.unwrap();
            assert_eq!(exit.code, exit_code);
            assert_eq!(exit.process_id, pid);
            assert!(!exit.termination_requested);
            assert!(
                exit.fault.is_none(),
                "external termination is not an observed exception"
            );
            assert!(
                exit.created_filetime
                    .as_ref()
                    .is_some_and(|value| value.len() == 18)
            );
            assert!(
                exit.exited_filetime
                    .as_ref()
                    .is_some_and(|value| value.len() == 18)
            );
            let repeated = diagnostics()
                .into_iter()
                .find(|value| value.kind == "icon")
                .unwrap();
            assert_eq!(
                repeated.exits, diagnostic.exits,
                "one exit must be recorded only once"
            );
        }
        drop(lane);
        let mut lane = lanes()[kind as usize].lock().unwrap();
        let started = Instant::now();
        let recovered: u64 = lane.call(
            executable,
            kind,
            RequestBody::Test(TestAction::Echo(2)),
            CALL_BUDGET,
        )?;
        let recovery_elapsed = started.elapsed();
        assert_eq!(
            recovered, 2,
            "the first request after a confirmed idle exit must recover"
        );
        assert!(recovery_elapsed < CLEANUP_BUDGET + CALL_BUDGET);
        assert!(!lane.retired);
        let exit = counters()[kind as usize]
            .last_exit
            .lock()
            .unwrap()
            .clone()
            .unwrap();
        assert_eq!(exit.code, exit_code);
        assert!(!exit.termination_requested);
        assert!(
            exit.cleanup_elapsed_ms
                .is_some_and(|elapsed| elapsed < 5_000)
        );
        assert_eq!(
            unsafe { WaitForSingleObject(handle.raw(), 0) },
            WAIT_OBJECT_0
        );
        assert!(
            diagnostics()
                .into_iter()
                .find(|value| value.kind == "icon")
                .unwrap()
                .process_id
                > 0,
            "a held busy lane must not block diagnostics"
        );
        assert!(lane.process.as_mut().unwrap().stop(CLEANUP_BUDGET));
        lane.process = None;
        println!(
            "NATIVE_IDLE_EXIT injected_code={exit_code:#x} observed_before_request={observe_first} recovery_ms={}",
            recovery_elapsed.as_millis()
        );
    }
    Ok(())
}

fn verify_timeout_cpu_boundary(executable: &std::path::Path) -> Result<(), String> {
    use std::sync::{Arc, atomic::AtomicBool};
    use windows::Win32::System::Threading::{
        GetCurrentThreadId, OpenProcess, OpenThread, PROCESS_QUERY_LIMITED_INFORMATION,
        PROCESS_SYNCHRONIZE, THREAD_QUERY_LIMITED_INFORMATION,
    };
    struct StopOnDrop(Arc<AtomicBool>);
    impl Drop for StopOnDrop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .max_blocking_threads(1)
        .build()
        .map_err(|error| error.to_string())?;
    let stopped = Arc::new(AtomicBool::new(false));
    let stop = StopOnDrop(stopped.clone());
    let (started, thread_id) = std::sync::mpsc::sync_channel(1);
    runtime.block_on(async {
        let mut busy = tokio::task::spawn_blocking(move || {
            started.send(unsafe { GetCurrentThreadId() }).unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            while !stopped.load(Ordering::Acquire) && Instant::now() < deadline {
                std::hint::spin_loop();
            }
        });
        let id = thread_id.recv_timeout(Duration::from_secs(3)).unwrap();
        let handle = super::super::handles::OwnedHandle::new(unsafe {
            OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, id).unwrap()
        })
        .unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(50), &mut busy)
                .await
                .is_err()
        );
        busy.abort();
        let before = cpu_time(handle.raw(), true);
        tokio::time::sleep(Duration::from_millis(150)).await;
        let after = cpu_time(handle.raw(), true);
        stop.0.store(true, Ordering::Release);
        busy.await.unwrap();
        assert!(
            after > before,
            "timeout and abort must leave the running blocking thread consuming CPU"
        );
        println!(
            "NATIVE_PROBE_THREAD_TIMEOUT cpu_after_timeout_100ns={}",
            after - before
        );
    });
    let mut lane = Lane::default();
    let _: u64 = lane.call(
        executable,
        ProbeKind::Name,
        RequestBody::Test(TestAction::Echo(0)),
        Duration::from_secs(10),
    )?;
    let process_id = lane.process.as_ref().unwrap().id();
    let handle = super::super::handles::OwnedHandle::new(
        unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                false,
                process_id,
            )
        }
        .map_err(|error| error.to_string())?,
    )
    .ok_or("CPU probe process handle missing")?;
    let before = cpu_time(handle.raw(), false);
    let result: Result<u64, _> = lane.call(
        executable,
        ProbeKind::Name,
        RequestBody::Test(TestAction::Busy),
        Duration::from_millis(200),
    );
    assert!(result.is_err());
    assert!(
        lane.process.is_none(),
        "deadline must reap the helper and its IO thread"
    );
    let after = final_cpu_time(handle.raw());
    assert!(after > before, "helper fault must have consumed real CPU");
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(
        cpu_time(handle.raw(), false),
        after,
        "helper CPU must stop after confirmed termination"
    );
    lane.retry_after = None;
    let reply: u64 = lane.call(
        executable,
        ProbeKind::Name,
        RequestBody::Test(TestAction::Echo(42)),
        Duration::from_secs(10),
    )?;
    assert_eq!(reply, 42);
    assert!(lane.process.as_mut().unwrap().stop(CLEANUP_BUDGET));
    println!(
        "NATIVE_PROBE_PROCESS_TIMEOUT cpu_before_exit_100ns={} cpu_after_exit_100ns=0 recovered=true",
        after - before
    );
    Ok(())
}

fn final_cpu_time(handle: windows::Win32::Foundation::HANDLE) -> u64 {
    use windows::Win32::{Foundation::WAIT_OBJECT_0, System::Threading::WaitForSingleObject};
    assert_eq!(unsafe { WaitForSingleObject(handle, 0) }, WAIT_OBJECT_0);
    let deadline = Instant::now() + Duration::from_secs(1);
    let mut total = cpu_time(handle, false);
    loop {
        std::thread::sleep(Duration::from_millis(100));
        let next = cpu_time(handle, false);
        if next == total {
            return total;
        }
        assert!(
            next > total && Instant::now() < deadline,
            "terminated process CPU did not settle"
        );
        total = next;
    }
}

fn cpu_time(handle: windows::Win32::Foundation::HANDLE, thread: bool) -> u64 {
    use windows::Win32::{
        Foundation::FILETIME,
        System::Threading::{GetProcessTimes, GetThreadTimes},
    };
    let (mut created, mut exited, mut kernel, mut user): (FILETIME, FILETIME, FILETIME, FILETIME) =
        Default::default();
    unsafe {
        if thread {
            GetThreadTimes(handle, &mut created, &mut exited, &mut kernel, &mut user)
        } else {
            GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user)
        }
    }
    .unwrap();
    ((u64::from(kernel.dwHighDateTime) << 32) | u64::from(kernel.dwLowDateTime))
        + ((u64::from(user.dwHighDateTime) << 32) | u64::from(user.dwLowDateTime))
}

fn verify_executable_paths(executable: &std::path::Path) -> Result<(), String> {
    let root = std::env::temp_dir().join(format!("piny probe paths {}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).map_err(|error| error.to_string())?;
    let path = root.join("Piny probe fixture.exe");
    std::fs::copy(executable, &path).map_err(|error| error.to_string())?;
    let mut lane = Lane::default();
    let result: Result<u64, _> = lane.call(
        &path,
        ProbeKind::Name,
        RequestBody::Test(TestAction::Echo(37)),
        Duration::from_secs(10),
    );
    if let Some(process) = lane.process.as_mut() {
        assert!(process.stop(CLEANUP_BUDGET));
    }
    drop(lane);
    std::fs::remove_file(&path).map_err(|error| error.to_string())?;
    std::fs::remove_dir(&root).map_err(|error| error.to_string())?;
    assert_eq!(
        result?, 37,
        "paths containing spaces must preserve the helper protocol"
    );
    let mut missing = Lane::default();
    let result: Result<u64, _> = missing.call(
        &path,
        ProbeKind::Name,
        RequestBody::Test(TestAction::Echo(1)),
        Duration::from_millis(50),
    );
    assert!(result.is_err());
    assert!(missing.process.is_none());
    assert!(missing.retry_after.is_some());
    Ok(())
}

fn verify_audio_apartment(executable: &std::path::Path) -> Result<(), String> {
    let mut process = ProbeProcess::start(executable, ProbeKind::Audio)?;
    let result = (|| -> Result<(), String> {
        let mut baseline = None;
        for id in 1..=32 {
            let reply = process
                .request(Request {
                    version: protocol::VERSION,
                    build: protocol::BUILD.into(),
                    id: id * 3,
                    body: RequestBody::Audio {
                        timestamp_ms: 1_000 + id as i64,
                    },
                })?
                .recv_timeout(Duration::from_secs(3))
                .map_err(|e| e.to_string())??;
            assert_eq!(reply.id, id * 3);
            let apartment = process
                .request(Request {
                    version: protocol::VERSION,
                    build: protocol::BUILD.into(),
                    id: id * 3 + 1,
                    body: RequestBody::Test(TestAction::ApartmentIsMta),
                })?
                .recv_timeout(Duration::from_secs(3))
                .map_err(|e| e.to_string())??;
            assert_eq!(
                apartment.result?,
                serde_json::json!(true),
                "audio MTA must stay initialized between queries"
            );
            if id == 8 || id == 32 {
                let response = process
                    .request(Request {
                        version: protocol::VERSION,
                        build: protocol::BUILD.into(),
                        id: id * 3 + 2,
                        body: RequestBody::Test(TestAction::ResourceSnapshot),
                    })?
                    .recv_timeout(Duration::from_secs(3))
                    .map_err(|e| e.to_string())??;
                let current = response.result?;
                if let Some(before) = baseline.as_ref() {
                    for (field, allowance) in [
                        ("handle_count", 24),
                        ("thread_count", 2),
                        ("private_usage_bytes", 16 * 1024 * 1024),
                    ] {
                        let before: &serde_json::Value = before;
                        assert!(
                            current[field].as_u64().expect("helper resource counter")
                                <= before[field]
                                    .as_u64()
                                    .expect("baseline helper resource counter")
                                    + allowance,
                            "audio helper resource growth: {field}: {before} -> {current}"
                        );
                    }
                    eprintln!("NATIVE_AUDIO_RESOURCES before={before} after={current}");
                } else {
                    baseline = Some(current);
                }
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        Ok(())
    })();
    assert!(process.stop(CLEANUP_BUDGET));
    result?;
    eprintln!("NATIVE_AUDIO_APARTMENT repeated_queries=32 retained_mta=true");
    Ok(())
}

fn verify_media_resources(executable: &std::path::Path) -> Result<(), String> {
    let mut process = ProbeProcess::start(executable, ProbeKind::Media)?;
    let result = (|| -> Result<(), String> {
        let mut baseline: Option<serde_json::Value> = None;
        for id in 1..=1_000 {
            let reply = process
                .request(Request {
                    version: protocol::VERSION,
                    build: protocol::BUILD.into(),
                    id: id * 3,
                    body: RequestBody::Media,
                })?
                .recv_timeout(Duration::from_secs(3))
                .map_err(|error| error.to_string())??;
            reply.result?;
            if matches!(id, 100 | 500 | 1_000) {
                let apartment = process
                    .request(Request {
                        version: protocol::VERSION,
                        build: protocol::BUILD.into(),
                        id: id * 3 + 1,
                        body: RequestBody::Test(TestAction::ApartmentIsMta),
                    })?
                    .recv_timeout(Duration::from_secs(3))
                    .map_err(|error| error.to_string())??;
                assert_eq!(
                    apartment.result?,
                    serde_json::json!(true),
                    "media WinRT apartment must outlive its manager"
                );
                let response = process
                    .request(Request {
                        version: protocol::VERSION,
                        build: protocol::BUILD.into(),
                        id: id * 3 + 2,
                        body: RequestBody::Test(TestAction::ResourceSnapshot),
                    })?
                    .recv_timeout(Duration::from_secs(3))
                    .map_err(|error| error.to_string())??;
                let current = response.result?;
                if let Some(before) = &baseline {
                    for (field, allowance) in [
                        ("handle_count", 24),
                        ("thread_count", 4),
                        ("private_usage_bytes", 512 * 1024),
                    ] {
                        assert!(
                            current[field].as_u64().expect("media resource counter")
                                <= before[field].as_u64().expect("media baseline counter")
                                    + allowance,
                            "media helper resource growth: {field}: {before} -> {current}"
                        );
                    }
                    eprintln!(
                        "NATIVE_MEDIA_RESOURCES queries={id} before={before} after={current}"
                    );
                } else {
                    baseline = Some(current);
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(())
    })();
    assert!(process.stop(CLEANUP_BUDGET));
    result?;
    Ok(())
}

fn verify_independent_fault_domains(executable: &std::path::Path) -> Result<(), String> {
    for kind in [
        ProbeKind::Name,
        ProbeKind::Icon,
        ProbeKind::Media,
        ProbeKind::Audio,
        ProbeKind::Foreground,
    ] {
        for fault in [TestAction::Busy, TestAction::PartialResponse] {
            let busy = matches!(fault, TestAction::Busy);
            let mut held = ProbeProcess::start(executable, kind)?;
            let pending = held.request(Request {
                version: protocol::VERSION,
                build: protocol::BUILD.into(),
                id: 1,
                body: RequestBody::Test(fault),
            })?;
            let mut independent = Lane::default();
            let available: u64 = independent.call(
                executable,
                if kind == ProbeKind::Foreground {
                    ProbeKind::Name
                } else {
                    ProbeKind::Foreground
                },
                RequestBody::Test(TestAction::Echo(41)),
                Duration::from_secs(10),
            )?;
            assert_eq!(
                available, 41,
                "separate facts lane must advance before the busy optional probe exits"
            );
            assert!(pending.try_recv().is_err());
            assert!(held.stop(CLEANUP_BUDGET));
            assert!(independent.process.as_mut().unwrap().stop(CLEANUP_BUDGET));
            verify_fault_deadline(
                executable,
                kind,
                if busy {
                    TestAction::Busy
                } else {
                    TestAction::PartialResponse
                },
            )?;
        }
    }
    Ok(())
}

fn verify_fault_deadline(
    executable: &std::path::Path,
    kind: ProbeKind,
    fault: TestAction,
) -> Result<(), String> {
    use windows::Win32::{
        Foundation::WAIT_OBJECT_0,
        System::Threading::{
            OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
            WaitForSingleObject,
        },
    };
    let busy = matches!(fault, TestAction::Busy);
    let mut lane = Lane::default();
    let echoed: u64 = lane.call(
        executable,
        kind,
        RequestBody::Test(TestAction::Echo(41)),
        Duration::from_secs(10),
    )?;
    assert_eq!(echoed, 41);
    let handle = super::super::handles::OwnedHandle::new(unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            false,
            lane.process.as_ref().unwrap().id(),
        )
        .map_err(|error| error.to_string())?
    })
    .ok_or("fault process handle missing")?;
    let before = cpu_time(handle.raw(), false);
    let started = Instant::now();
    let result: Result<u64, _> = lane.call(
        executable,
        kind,
        RequestBody::Test(fault),
        Duration::from_millis(250),
    );
    assert_eq!(result.unwrap_err(), "probe deadline exceeded");
    assert!(started.elapsed() < CLEANUP_BUDGET + Duration::from_secs(1));
    assert!(
        lane.process.is_none(),
        "fault deadline must reap its helper"
    );
    assert!(!lane.retired);
    assert_eq!(
        unsafe { WaitForSingleObject(handle.raw(), 0) },
        WAIT_OBJECT_0
    );
    let after = final_cpu_time(handle.raw());
    if busy {
        assert!(after > before, "busy fault must consume real CPU");
    }
    let cooldown: Result<u64, _> = lane.call(
        executable,
        kind,
        RequestBody::Test(TestAction::Echo(42)),
        Duration::from_secs(1),
    );
    assert_eq!(cooldown.unwrap_err(), "probe cooling down");
    assert!(
        lane.process.is_none(),
        "cooldown must not spawn a replacement"
    );
    std::thread::sleep(
        lane.retry_after
            .unwrap()
            .saturating_duration_since(Instant::now()),
    );
    assert_eq!(
        cpu_time(handle.raw(), false),
        after,
        "fault helper CPU must stay stopped throughout cooldown"
    );
    let recovered: u64 = lane.call(
        executable,
        kind,
        RequestBody::Test(TestAction::Echo(43)),
        Duration::from_secs(10),
    )?;
    assert_eq!(recovered, 43);
    assert_eq!(lane.failures, 0);
    assert!(lane.retry_after.is_none());
    assert!(lane.process.as_mut().unwrap().stop(CLEANUP_BUDGET));
    println!(
        "NATIVE_FAULT_DEADLINE kind={} fault={} cpu_before_exit_100ns={} cpu_after_exit_100ns=0 recovered=true",
        kind.argument(),
        if busy { "busy" } else { "partial-response" },
        after - before
    );
    Ok(())
}

fn verify_parent_crash(executable: &std::path::Path) -> Result<(), String> {
    use windows::Win32::{
        Foundation::WAIT_OBJECT_0,
        System::Threading::{
            OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
            WaitForSingleObject,
        },
    };
    let mut lane = Lane::default();
    let descendant: u32 = lane.call(
        executable,
        ProbeKind::Name,
        RequestBody::Test(TestAction::SpawnBusyDescendant),
        Duration::from_secs(10),
    )?;
    let owned = super::super::handles::OwnedHandle::new(
        unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                false,
                descendant,
            )
        }
        .map_err(|error| error.to_string())?,
    )
    .ok_or("descendant handle missing")?;
    let cpu = || cpu_time(owned.raw(), false);
    let first = cpu();
    let deadline = Instant::now() + Duration::from_secs(3);
    while cpu() <= first + 100_000 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        cpu() > first + 100_000,
        "injected descendant must really consume CPU"
    );
    let parent = lane.process.as_mut().unwrap();
    let reply = parent.request(Request {
        version: protocol::VERSION,
        build: protocol::BUILD.into(),
        id: 2,
        body: RequestBody::Test(TestAction::Crash),
    })?;
    assert!(!matches!(
        reply.recv_timeout(Duration::from_secs(3)),
        Ok(Ok(_))
    ));
    assert_eq!(
        unsafe { WaitForSingleObject(owned.raw(), 3_000) },
        WAIT_OBJECT_0,
        "parent exit left a hot descendant"
    );
    let stopped = final_cpu_time(owned.raw());
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(
        cpu(),
        stopped,
        "terminated descendant CPU must stop increasing"
    );
    assert!(parent.stop(CLEANUP_BUDGET));
    Ok(())
}
