use std::{
    io,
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

#[test]
fn fixed_profile_has_one_writer_and_can_stop_and_reopen() -> io::Result<()> {
    let app_data = tempfile::tempdir()?;
    for _ in 0..2 {
        let mut host = Host(patina(app_data.path()).spawn()?);
        let profile = app_data.path().join("Patina");
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            assert!(host.0.try_wait()?.is_none(), "后台录制应保持运行");
            if profile.join("patina.db").is_file() {
                break;
            }
            assert!(Instant::now() < deadline, "后台未创建数据库");
            thread::sleep(Duration::from_millis(20));
        }
        assert!(patina(app_data.path()).status()?.success());
        assert!(host.0.try_wait()?.is_none());
        assert!(patina(app_data.path()).arg("--stop").status()?.success());
        assert!(host.0.wait()?.success());
        assert!(profile.join("patina.db").is_file());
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
