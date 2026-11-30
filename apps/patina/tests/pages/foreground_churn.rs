use super::*;

const GROUPS: usize = 20;

pub(super) fn count_rank_controls(d: &mut Driver) -> Result<(), Error> {
    let list = d.ready(UIA_AutomationIdPropertyId, "trend-objects")?;
    let buttons = unsafe {
        let condition = d.ui.CreatePropertyCondition(
            UIA_ControlTypePropertyId,
            &VARIANT::from(UIA_ButtonControlTypeId.0),
        )?;
        list.FindAll(TreeScope_Descendants, &condition)?.Length()?
    };
    assert!(buttons > 0, "the ranking has no accessible controls");
    d.event("rank-controls", json!({"buttons": buttons}))
}

pub(super) fn seed_catalog(db: &Path) -> Result<(), Error> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    rt.block_on(async {
        let mut conn = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(db)).await?;
        let mut tx = conn.begin().await?;
        let start: i64 = sqlx::query_scalar("SELECT MAX(start_time) FROM sessions WHERE exe_name='bench00.exe'").fetch_one(&mut *tx).await?;
        for group in 0..GROUPS {
            for i in 0..16 {
                let exe = format!("stream{group:02}-{i:02}.exe");
                let name = format!("Stream {group:02}-{i:02}");
                let stamp = start + ((group*16+i) as i64)*2000;
                sqlx::query("INSERT INTO sessions(exe_name,app_name,start_time,end_time,duration) VALUES(?,?,?,?,1000)").bind(&exe).bind(name).bind(stamp).bind(stamp+1000).execute(&mut *tx).await?;
                sqlx::query("INSERT INTO icon_cache(exe_name,icon_base64,last_updated) SELECT ?,icon_base64,1 FROM icon_cache WHERE exe_name='bench00.exe'").bind(exe).execute(&mut *tx).await?;
            }
        }
        tx.commit().await?;
        conn.close().await?;
        Ok(())
    })
}

pub(super) fn visit_catalog(d: &mut Driver) -> Result<(), Error> {
    let date = Local::now().date_naive();
    d.visit(
        0,
        "History",
        "View details for Studio",
        false,
        Some("History"),
    )?;
    for ago in 1..=12 {
        let previous = (date - chrono::Duration::days(ago)).to_string();
        d.visit(0, "Previous day", &previous, false, None)?;
    }
    for group in 0..GROUPS {
        if group % 4 == 0 {
            d.visit(0, "Today", "View details for Studio", false, Some("Today"))?;
            d.visit(
                0,
                "Classification",
                "Search apps",
                false,
                Some("Classification"),
            )?;
        }
        let edit = d.ready(UIA_NamePropertyId, "Search apps")?;
        let value: IUIAutomationValuePattern =
            unsafe { edit.GetCurrentPatternAs(UIA_ValuePatternId)? };
        for half in [0, 1] {
            let query = format!("Stream {group:02}-{half}");
            unsafe {
                value.SetValue(&query.as_str().into())?;
            }
            d.ready(UIA_NamePropertyId, &format!("Category ･ {query}0"))?;
        }
        d.event(
            "catalog-group",
            json!({"groupsVisited":group+1,"appsPerGroup":16}),
        )?;
    }
    d.visit(0, "Today", "View details for Studio", false, Some("Today"))?;
    d.event("round", json!(0))
}
