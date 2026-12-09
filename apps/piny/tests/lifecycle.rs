use std::{
    fs,
    io::{self, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

fn piny(app_data: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_piny"));
    command
        .env("APPDATA", app_data)
        .stderr(Stdio::inherit())
        .stdout(Stdio::null());
    command
}

struct Host(Child);

impl Drop for Host {
    fn drop(&mut self) {
        if self.0.try_wait().is_ok_and(|status| status.is_none()) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn scrape(address: SocketAddr) -> io::Result<String> {
    let timeout = Duration::from_secs(2);
    let mut connection = TcpStream::connect_timeout(&address, timeout)?;
    connection.set_read_timeout(Some(timeout))?;
    connection.set_write_timeout(Some(timeout))?;
    write!(
        connection,
        "GET /metrics HTTP/1.1\r\nHost: {address}\r\n\r\n"
    )?;
    let mut response = String::new();
    connection.read_to_string(&mut response)?;
    assert!(response.starts_with("HTTP/1.1 200 OK\r\n"), "{response}");
    Ok(response)
}

fn wait_for_scrape(
    host: &mut Host,
    address: SocketAddr,
    ready: impl Fn(&str) -> bool,
) -> io::Result<String> {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        assert!(host.0.try_wait()?.is_none(), "后台采集应保持运行");
        match scrape(address) {
            Ok(response) if ready(&response) => return Ok(response),
            Ok(_) => (),
            Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => (),
            Err(error) => return Err(error),
        }
        assert!(Instant::now() < deadline, "未收到预期的指标");
        thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn profile_has_one_exporter_and_can_stop_and_reopen() -> io::Result<()> {
    let app_data = tempfile::tempdir()?;
    let profile = app_data.path().join("Piny");
    fs::create_dir(&profile)?;
    let socket = TcpListener::bind("127.0.0.1:0")?;
    let address = socket.local_addr()?;
    let config = format!(r#"{{"listen":"{address}"}}"#);
    fs::write(profile.join("exporter.json"), &config)?;
    drop(socket);

    for _ in 0..2 {
        let mut host = Host(piny(app_data.path()).spawn()?);
        wait_for_scrape(&mut host, address, |response| {
            response.contains("# TYPE piny_activity_state gauge")
        })?;
        assert_eq!(profile.read_dir()?.count(), 2);
        assert!(piny(app_data.path()).status()?.success());
        assert!(host.0.try_wait()?.is_none());
        assert!(piny(app_data.path()).arg("--stop").status()?.success());
        assert!(host.0.wait()?.success());
        drop(TcpListener::bind(address)?);
        assert_eq!(fs::read_to_string(profile.join("exporter.json"))?, config);
    }
    Ok(())
}

#[cfg(debug_assertions)]
#[test]
fn native_samples_export_executable_names_without_titles_or_paths() -> io::Result<()> {
    let app_data = tempfile::tempdir()?;
    let profile = app_data.path().join("Piny");
    fs::create_dir(&profile)?;
    let fixture = serde_json::json!({
        "foreground": {
            "hwnd": "0x1", "root_owner_hwnd": "0x1", "process_id": 42,
            "window_class": "fixture", "title": "secret document", "exe_name": "Fixture.EXE",
            "process_path": "C:\\Private\\Fixture.EXE", "is_afk": false, "idle_time_ms": 0
        }
    });
    fs::write(
        app_data.path().join("native-probe-fixture.json"),
        fixture.to_string(),
    )?;
    let socket = TcpListener::bind("127.0.0.1:0")?;
    let address = socket.local_addr()?;
    drop(socket);

    fs::write(
        profile.join("exporter.json"),
        format!(r#"{{"listen":"{address}"}}"#),
    )?;
    let mut host = Host(
        piny(app_data.path())
            .env("PINY_E2E", "1")
            .env("PINY_E2E_NATIVE_FIXTURE", "1")
            .env("PINY_E2E_DATA_ROOT", app_data.path())
            .spawn()?,
    );
    let response = wait_for_scrape(&mut host, address, |response| {
        response.lines().any(|line| {
            line.strip_prefix("piny_app_active_seconds_total{app=\"fixture.exe\"} ")
                .is_some_and(|value| value.parse::<f64>().is_ok_and(|seconds| seconds > 0.0))
        })
    })?;
    assert!(
        response
            .lines()
            .any(|line| line.starts_with("piny_last_successful_sample_timestamp_seconds "))
    );
    assert!(!response.contains("secret document"));
    assert!(!response.contains("Private"));
    assert!(piny(app_data.path()).arg("--stop").status()?.success());
    assert!(host.0.wait()?.success());
    assert_eq!(profile.read_dir()?.count(), 2);
    Ok(())
}
