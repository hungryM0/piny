#![windows_subsystem = "windows"]

mod lifecycle;

use patina_activity::{ActivityBridges, ActivityMaintenance, Recorder, RecordingSignals};
use std::{
    fs::{self, File},
    io,
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::Arc,
};
use windows::Win32::Foundation::ERROR_SHARING_VIOLATION;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if let Some(code) = patina_windows_integration::windows::native_probe::run_if_requested() {
        std::process::exit(code);
    }
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    match args.as_slice() {
        [] => run(&profile_directory()?),
        [command] if command == "--stop" => {
            let profile = profile_directory()?;
            if profile.try_exists()? {
                lifecycle::stop(&profile.canonicalize()?)?;
            }
            Ok(())
        }
        _ => Err("用法：patina.exe [--stop]".into()),
    }
}

fn profile_directory() -> io::Result<PathBuf> {
    let app_data = std::env::var_os("APPDATA").ok_or_else(|| io::Error::other("缺少 APPDATA"))?;
    let app_data = PathBuf::from(app_data);
    if !app_data.is_absolute() || !app_data.is_dir() {
        return Err(io::Error::other("APPDATA 必须是已存在的绝对目录"));
    }
    Ok(app_data.join("Patina"))
}

fn lock_profile(root: &Path) -> io::Result<Option<File>> {
    match fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .share_mode(0)
        .open(root.join("instance.lock"))
    {
        Ok(file) => Ok(Some(file)),
        Err(error) if error.raw_os_error() == Some(ERROR_SHARING_VIOLATION.0 as i32) => Ok(None),
        Err(error) => Err(error),
    }
}

fn run(profile: &Path) -> Result<(), Box<dyn std::error::Error>> {
    fs::create_dir_all(profile)?;
    let profile = profile.canonicalize()?;
    let Some(_lock) = lock_profile(&profile)? else {
        return Ok(());
    };
    let stop = lifecycle::StopEvent::create(&profile)?;
    let database = patina_activity::prepare_database_for_startup(&profile)?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    let pool = runtime.block_on(patina_activity::open_database(&database))?;
    let result = (|| -> Result<(), Box<dyn std::error::Error>> {
        runtime.block_on(patina_activity::ensure_machine_id(&pool))?;
        let preferences = runtime.block_on(patina_activity::load_app_preferences(pool.clone()))?;
        let signals = RecordingSignals::new(|| {});
        let recorder = Recorder::start(&runtime, pool.clone(), signals.clone())?;
        let bridges = Arc::new(ActivityBridges::new(pool.clone(), signals));
        let mut maintenance =
            ActivityMaintenance::start(&runtime, pool.clone(), bridges, &preferences);
        let result = lifecycle::run(stop, recorder.control());
        let maintenance_result = maintenance.shutdown();
        let recording_result = recorder.shutdown();
        result?;
        maintenance_result?;
        recording_result?;
        Ok(())
    })();
    runtime.block_on(pool.close());
    result
}
