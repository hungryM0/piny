use crate::domain::backup::BackupSetting;
use sqlx::{Pool, Row, Sqlite, Transaction};
#[cfg(test)]
mod read_tests;

#[derive(Debug, serde::Serialize, sqlx::FromRow)]
pub struct SettingRow {
    pub key: String,
    pub value: String,
}

pub async fn load_rows(
    pool: &Pool<Sqlite>,
    key: Option<&str>,
    key_prefix: Option<&str>,
) -> Result<Vec<SettingRow>, sqlx::Error> {
    match (key, key_prefix) {
        (Some(_), Some(_)) => Err(sqlx::Error::Protocol(
            "choose a setting key or prefix, not both".into(),
        )),
        (Some(key), None) => {
            sqlx::query_as("SELECT key, value FROM settings WHERE key = ?")
                .bind(key)
                .fetch_all(pool)
                .await
        }
        (None, Some(prefix)) => {
            let pattern = format!(
                "{}%",
                prefix
                    .replace('\\', "\\\\")
                    .replace('%', "\\%")
                    .replace('_', "\\_")
            );
            sqlx::query_as(
                "SELECT key, value FROM settings WHERE key LIKE ? ESCAPE '\\' ORDER BY key",
            )
            .bind(pattern)
            .fetch_all(pool)
            .await
        }
        (None, None) => {
            sqlx::query_as("SELECT key, value FROM settings ORDER BY key")
                .fetch_all(pool)
                .await
        }
    }
}

pub async fn fetch_all_for_backup(pool: &Pool<Sqlite>) -> Result<Vec<BackupSetting>, String> {
    let rows = sqlx::query("SELECT key, value FROM settings ORDER BY key ASC")
        .fetch_all(pool)
        .await
        .map_err(|error| format!("failed to read settings for backup: {error}"))?;

    Ok(rows
        .into_iter()
        .map(|row| BackupSetting {
            key: row.get("key"),
            value: row.get("value"),
        })
        .collect())
}

pub async fn insert_missing_for_restore(
    tx: &mut Transaction<'_, Sqlite>,
    settings: &[BackupSetting],
) -> Result<(), String> {
    for setting in settings {
        sqlx::query("INSERT OR IGNORE INTO settings (key, value) VALUES (?, ?)")
            .bind(&setting.key)
            .bind(&setting.value)
            .execute(&mut **tx)
            .await
            .map_err(|error| format!("failed to merge restore settings: {error}"))?;
    }

    super::app_links::validate_in_tx(tx).await?;
    Ok(())
}
