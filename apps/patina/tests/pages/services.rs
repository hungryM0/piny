use super::*;
use serde_json::{Value, json};
use std::{net::TcpListener, time::Duration};

fn edit(hwnd: HWND, name: &str, value: &str) -> Result<(), Error> {
    let field = wait(name, || {
        controls(hwnd).ok()?.into_iter().find_map(|el| unsafe {
            if el.CurrentName().ok()? != name {
                return None;
            }
            el.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                .ok()
        })
    })?;
    unsafe {
        field.SetValue(&value.into())?;
    }
    Ok(())
}

#[test]
#[ignore = "isolated Win32 desktop"]
fn settings_remote_status_bridge() -> Result<(), Error> {
    if !patina_test_support::run_case()? {
        return Ok(());
    }
    let _com = ComApartment::init()?;
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let root = tempfile::tempdir()?;
    let profile = root.path().join(patina::PROFILE_DIRECTORY);
    fs::create_dir(&profile)?;
    let db = profile.join("patina.db");
    seed(&db)?;
    let remote = TcpListener::bind(("127.0.0.1", 0))?;
    let address = remote.local_addr()?;
    remote.set_nonblocking(true)?;
    let launch = || {
        Command::new(env!("CARGO_BIN_EXE_patina"))
            .arg("--today")
            .env("PATINA_PROFILE_PARENT", root.path())
            .env("PATINA_E2E_DATA_ROOT", root.path())
            .env("PATINA_E2E", "1")
            .spawn()
            .map(TestChild)
    };
    let mut app = launch()?;
    let pid = app.0.id();
    let main = || children::find(pid, |p| window(p, w!("Patina")));
    let hwnd = wait("main window", main)?;
    click(hwnd, "Settings")?;
    let switch = |hwnd, name: &str| -> Result<(), Error> {
        let control = wait(name, || {
            controls(hwnd).ok()?.into_iter().find(|el| unsafe {
                el.CurrentName().is_ok_and(|n| n == name)
                    && el
                        .GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
                        .is_ok()
            })
        })?;
        activate_control(hwnd, &control, true)
    };
    switch(hwnd, "Remote push")?;
    edit(hwnd, "Endpoint URL", &format!("ws://{address}/ws"))?;
    click(hwnd, "Save").map_err(|e| format!("save configured services: {e}"))?;
    wait("saved services", || named(hwnd, "Saved"))?;
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let mut conn = rt.block_on(SqliteConnection::connect_with(
        &SqliteConnectOptions::new().filename(&db),
    ))?;
    let setting = |key: &str, c: &mut SqliteConnection| -> Result<String, Error> {
        Ok(rt.block_on(
            sqlx::query_scalar("SELECT value FROM settings WHERE key=?")
                .bind(key)
                .fetch_one(c),
        )?)
    };
    assert_eq!(setting("remote_status_bridge_token", &mut conn)?.len(), 48);
    let (peer, _) = wait("worker connection", || remote.accept().ok())?;
    peer.set_nonblocking(false)?;
    peer.set_read_timeout(Some(Duration::from_secs(12)))?;
    let mut ws = tungstenite::accept(peer)?;
    let auth: Value = serde_json::from_str(ws.read()?.to_text()?)?;
    assert_eq!(auth["type"], "auth");
    assert!(auth["token"].as_str() == Some(&setting("remote_status_bridge_token", &mut conn)?));
    ws.send(tungstenite::Message::text(
        json!({"type":"auth-ok"}).to_string(),
    ))?;
    let snapshot: Value = serde_json::from_str(ws.read()?.to_text()?)?;
    assert_eq!(snapshot["type"], "snapshot");
    assert_eq!(
        snapshot["machineId"],
        setting("remote_status_bridge_machine_id", &mut conn)?
    );
    unsafe {
        PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0))?;
    }
    wait("renderer closed", || main().is_none().then_some(()))?;
    ws.send(tungstenite::Message::text(r#"{"type":"ping"}"#))?;
    let pong: Value = serde_json::from_str(ws.read()?.to_text()?)?;
    assert_eq!(pong["type"], "pong");
    let tray = window(pid, w!("Patina Tray")).ok_or("missing tray")?;
    let machine = setting("remote_status_bridge_machine_id", &mut conn)?;
    command(tray, 2)?;
    assert!(wait("first host exit", || app.0.try_wait().ok().flatten())?.success());
    let mut app = launch()?;
    let pid = app.0.id();
    let tray = wait("new host", || window(pid, w!("Patina Tray")))?;
    let reopened = wait("reopened", || {
        children::find(pid, |p| window(p, w!("Patina")))
    })?;
    assert_eq!(
        machine,
        setting("remote_status_bridge_machine_id", &mut conn)?
    );
    click(reopened, "Settings")?;
    switch(reopened, "Remote push")?;
    click(reopened, "Save").map_err(|e| format!("save remote disable: {e}"))?;
    wait("saved remote disable", || named(reopened, "Saved"))?;
    command(tray, 2)?;
    assert!(wait("exit", || app.0.try_wait().ok().flatten())?.success());
    Ok(())
}
