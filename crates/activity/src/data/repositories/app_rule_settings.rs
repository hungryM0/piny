use crate::data::sqlite_error::SqliteOperationError;
use crate::domain::app_management::AppSettingsSnapshot;
pub use crate::domain::app_management::APP_OVERRIDE_KEY_PREFIX;
#[cfg(test)]
use sqlx::Pool;
use sqlx::{Sqlite, Transaction};

const MAX_SETTING_KEY_LEN: usize = 256;
const MAX_SETTING_VALUE_LEN: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppRuleMutation {
    pub key: String,
    pub value: Option<String>,
}

pub async fn load_app_settings_snapshot_in_tx(
    tx: &mut Transaction<'_, Sqlite>,
) -> Result<AppSettingsSnapshot, String> {
    let rows = sqlx::query_as(APP_RULE_SETTINGS_QUERY)
        .fetch_all(&mut **tx)
        .await
        .map_err(|error| format!("failed to read application settings: {error}"))?;
    Ok(AppSettingsSnapshot::from_settings(rows))
}

const APP_RULE_SETTINGS_QUERY: &str = "SELECT key, value FROM settings
     WHERE key GLOB '__app_link::*' OR key GLOB '__app_override::*'";

#[cfg(test)]
pub async fn commit_app_rule_mutations(
    pool: &Pool<Sqlite>,
    mutations: &[AppRuleMutation],
) -> Result<(), SqliteOperationError> {
    if mutations.is_empty() {
        return Ok(());
    }

    let mut tx = pool.begin().await.map_err(|error| {
        SqliteOperationError::from_sqlx("start application settings transaction", error)
    })?;

    apply_app_rule_mutations_in_tx(&mut tx, mutations).await?;

    tx.commit().await.map_err(|error| {
        SqliteOperationError::from_sqlx("commit application settings transaction", error)
    })?;

    Ok(())
}

pub async fn apply_app_rule_mutations_in_tx(
    tx: &mut Transaction<'_, Sqlite>,
    mutations: &[AppRuleMutation],
) -> Result<(), SqliteOperationError> {
    for mutation in mutations {
        validate_app_rule_mutation(mutation)?;

        if mutation.key.starts_with(super::app_links::APP_LINK_PREFIX) {
            super::app_links::apply_change(tx, &mutation.key, mutation.value.as_deref()).await?;
            continue;
        }
        if let Some(value) = &mutation.value {
            sqlx::query(
                "INSERT INTO settings (key, value) VALUES (?, ?)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            )
            .bind(&mutation.key)
            .bind(value)
            .execute(&mut **tx)
            .await
            .map_err(|error| SqliteOperationError::from_sqlx("save application setting", error))?;
        } else {
            sqlx::query("DELETE FROM settings WHERE key = ?")
                .bind(&mutation.key)
                .execute(&mut **tx)
                .await
                .map_err(|error| {
                    SqliteOperationError::from_sqlx("delete application setting", error)
                })?;
        }
    }
    super::app_links::validate_in_tx(tx)
        .await
        .map_err(|message| {
            SqliteOperationError::invalid_input("validate application associations", message)
        })?;
    Ok(())
}

fn validate_app_rule_mutation(mutation: &AppRuleMutation) -> Result<(), SqliteOperationError> {
    if !is_allowed_app_rule_key(&mutation.key) {
        return Err(SqliteOperationError::invalid_input(
            "validate application setting",
            format!("invalid key `{}`", mutation.key),
        ));
    }

    if let Some(value) = &mutation.value {
        if value.len() > MAX_SETTING_VALUE_LEN {
            return Err(SqliteOperationError::invalid_input(
                "validate application setting",
                format!("value is too large for key `{}`", mutation.key),
            ));
        }

        if mutation.key.starts_with(APP_OVERRIDE_KEY_PREFIX) {
            serde_json::from_str::<serde_json::Value>(value).map_err(|error| {
                SqliteOperationError::invalid_input(
                    "validate application setting",
                    format!("invalid override value for key `{}`: {error}", mutation.key),
                )
            })?;
        }
    }

    Ok(())
}

fn is_allowed_app_rule_key(key: &str) -> bool {
    if key.is_empty() || key.len() > MAX_SETTING_KEY_LEN {
        return false;
    }

    [super::app_links::APP_LINK_PREFIX, APP_OVERRIDE_KEY_PREFIX]
        .iter()
        .any(|prefix| key.starts_with(prefix) && key.len() > prefix.len())
}
