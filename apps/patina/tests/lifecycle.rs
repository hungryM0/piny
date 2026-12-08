use std::{
    fs,
    io::{self, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

fn patina(app_data: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_patina"));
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
fn profile_has_one_exporter_and_can_stop_and_reopen_without_sqlite() -> io::Result<()> {
    let app_data = tempfile::tempdir()?;
    let profile = app_data.path().join("Patina");
    fs::create_dir(&profile)?;
    let socket = TcpListener::bind("127.0.0.1:0")?;
    let address = socket.local_addr()?;
    let config = format!(r#"{{"listen":"{address}"}}"#);
    fs::write(profile.join("exporter.json"), &config)?;
    drop(socket);

    for existing_database in [false, true] {
        let mut host = Host(patina(app_data.path()).spawn()?);
        wait_for_scrape(&mut host, address, |response| {
            response.contains("# TYPE patina_anonymous_active_seconds_total counter")
        })?;
        assert_eq!(
            profile.read_dir()?.count(),
            if existing_database { 5 } else { 2 }
        );
        assert!(patina(app_data.path()).status()?.success());
        assert!(host.0.try_wait()?.is_none());
        assert!(patina(app_data.path()).arg("--stop").status()?.success());
        assert!(host.0.wait()?.success());
        drop(TcpListener::bind(address)?);
        assert_eq!(fs::read_to_string(profile.join("exporter.json"))?, config);
        if !existing_database {
            assert_eq!(profile.read_dir()?.count(), 2);
            fs::write(profile.join("patina.db"), b"historical database")?;
            fs::write(profile.join("patina.db-wal"), b"historical WAL")?;
            fs::write(
                profile.join("database-location.json"),
                b"historical location",
            )?;
        }
    }
    assert_eq!(profile.read_dir()?.count(), 5);
    assert_eq!(fs::read(profile.join("patina.db"))?, b"historical database");
    assert_eq!(fs::read(profile.join("patina.db-wal"))?, b"historical WAL");
    assert_eq!(
        fs::read(profile.join("database-location.json"))?,
        b"historical location"
    );
    Ok(())
}

#[cfg(debug_assertions)]
#[test]
fn native_samples_reach_metrics_and_anonymous_rules_hide_identity() -> io::Result<()> {
    let app_data = tempfile::tempdir()?;
    let profile = app_data.path().join("Patina");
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

    for anonymous in [false, true] {
        let key = if anonymous {
            "patina_anonymous_active_seconds_total "
        } else {
            "patina_app_active_seconds_total{app=\"fixture.exe\"} "
        };
        let anonymous_apps = if anonymous {
            vec!["Fixture.EXE"]
        } else {
            vec![]
        };
        let config = serde_json::json!({
            "listen": address.to_string(), "anonymous_apps": anonymous_apps
        });
        fs::write(profile.join("exporter.json"), config.to_string())?;
        let mut host = Host(
            patina(app_data.path())
                .env("PATINA_E2E", "1")
                .env("PATINA_E2E_NATIVE_FIXTURE", "1")
                .env("PATINA_E2E_DATA_ROOT", app_data.path())
                .spawn()?,
        );
        let response = wait_for_scrape(&mut host, address, |response| {
            response.lines().any(|line| {
                line.strip_prefix(key)
                    .is_some_and(|value| value.parse::<f64>().is_ok_and(|seconds| seconds > 0.0))
            })
        })?;
        assert!(
            response
                .lines()
                .any(|line| line.starts_with("patina_last_successful_sample_timestamp_seconds "))
        );
        assert!(!response.contains("secret document"));
        assert!(!response.contains("Private"));
        if anonymous {
            assert!(!response.contains("fixture.exe"));
        }
        assert!(patina(app_data.path()).arg("--stop").status()?.success());
        assert!(host.0.wait()?.success());
        assert_eq!(profile.read_dir()?.count(), 2);
    }
    Ok(())
}

#[test]
fn removed_command_line_entries_cannot_create_a_profile() -> io::Result<()> {
    let app_data = tempfile::tempdir()?;
    for option in ["--main", "--today", "--mini", "--profile-parent", "-a"] {
        assert!(!patina(app_data.path()).arg(option).status()?.success());
    }
    assert!(patina(app_data.path()).arg("--stop").status()?.success());
    assert_eq!(app_data.path().read_dir()?.count(), 0);
    Ok(())
}
