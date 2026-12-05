use super::{analysis, history, today};
use crate::platform::clock::unix_timestamp_millis_i64;
use sqlx::SqlitePool;

pub struct ActivityQueries {
    pool: SqlitePool,
}

impl ActivityQueries {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    pub async fn load_today_summary(&self) -> Result<crate::DaySummary, String> {
        self.load_day_summary_at(unix_timestamp_millis_i64()).await
    }

    pub async fn load_day_summary_at(&self, as_of_ms: i64) -> Result<crate::DaySummary, String> {
        today::load_day_summary_at(self.pool.clone(), as_of_ms).await
    }

    pub async fn icons(&self, keys: Vec<String>) -> Result<Vec<(String, Vec<u8>)>, String> {
        today::icons(self.pool.clone(), keys).await
    }

    pub async fn trends(&self, range: Option<(i64, i64)>) -> Result<crate::Trends, String> {
        analysis::load(self.pool.clone(), range).await
    }

    pub async fn history(
        &self,
        day: i64,
        app: Option<String>,
        titles: bool,
        last_successful_sample_ms: Option<i64>,
    ) -> Result<crate::HistoryDay, String> {
        history::load(
            self.pool.clone(),
            day,
            app,
            titles,
            last_successful_sample_ms,
        )
        .await
    }
}
