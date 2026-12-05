use chrono::{Local, TimeZone};
use std::path::Path;

pub type Error = Box<dyn std::error::Error>;

pub fn seed(db: &Path) -> Result<(), Error> {
    seed_profile_on(db, Local::now().date_naive())
}

pub fn seed_profile_on(db: &Path, date: chrono::NaiveDate) -> Result<(), Error> {
    let start = Local
        .from_local_datetime(&date.and_hms_opt(0, 0, 0).unwrap())
        .earliest()
        .unwrap()
        .timestamp_millis();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    rt.block_on(async {
        let pool = patina_activity::open_database(db).await?;
        let mut c = pool.acquire().await?;
        for (key,value) in [
            ("tracking_paused", "1"),
            ("__app_override::studio.exe", r##"{"displayName":"Studio"}"##),
        ] {
            sqlx::query("INSERT OR REPLACE INTO settings(key,value) VALUES (?,?)").bind(key).bind(value).execute(&mut *c).await?;
        }
        let minute = 60_000;
        for (exe,name,lo,hi) in [("studio.exe","Studio",-30,45),("writer.exe","Writer",45,65)] {
            sqlx::query("INSERT INTO sessions(exe_name,app_name,start_time,end_time,duration) VALUES (?,?,?,?,?)")
                .bind(exe).bind(name).bind(start+lo*minute).bind(start+hi*minute).bind((hi-lo)*minute).execute(&mut *c).await?;
        }
        sqlx::query("INSERT INTO anonymous_activity(id,start_time,end_time,observed_until) VALUES ('anon',?,?,?)")
            .bind(start+65*minute).bind(start+70*minute).bind(start+70*minute).execute(&mut *c).await?;
        drop(c);
        pool.close().await;
        Ok::<(),Error>(())
    })?;
    Ok(())
}
