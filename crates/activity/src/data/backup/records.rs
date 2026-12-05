use crate::data::repositories;
use crate::domain::backup::BackupRecords;
use sqlx::{Pool, Sqlite};

pub(super) async fn load_backup_records(pool: &Pool<Sqlite>) -> Result<BackupRecords, String> {
    let sessions = repositories::sessions::fetch_all_for_backup(pool).await?;
    let title_samples = repositories::session_title_samples::fetch_all_for_backup(pool).await?;
    let settings = repositories::settings::fetch_all_for_backup(pool).await?;
    let icon_cache = repositories::icon_cache::fetch_all_for_backup(pool).await?;
    Ok(BackupRecords {
        sessions,
        title_samples,
        settings,
        icon_cache,
    })
}
