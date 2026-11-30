use crate::data::{
    activity_read_model::load_range_in_tx,
    repositories::{
        classification_settings::load_classification_snapshot_in_tx,
        sessions::read::earliest_activity_start,
    },
};
use crate::domain::activity_read_model::ANONYMOUS_ACTIVITY_KEY;
use crate::platform::clock::{local_day_range_at, unix_timestamp_millis_i64};
pub use patina_activity_model::views::analysis::{Series, SeriesKind, Trends};
use std::collections::BTreeMap;

pub(super) async fn load(
    pool: sqlx::SqlitePool,
    range: Option<(i64, i64)>,
    kind: SeriesKind,
    locale: crate::Locale,
) -> Result<Trends, String> {
    let now = unix_timestamp_millis_i64();
    let earliest = earliest_activity_start(&pool)
        .await
        .map_err(|e| e.to_string())?;
    let (from, to) = match range {
        Some((a, b)) => (local_day_range_at(a)?.0, local_day_range_at(b)?.1.min(now)),
        None => (local_day_range_at(earliest.unwrap_or(now))?.0, now),
    };
    if from < 0 || to < from {
        return Err("invalid trend dates".into());
    }
    let mut days = Vec::new();
    let mut day = from;
    while day < to {
        days.push(day);
        day = local_day_range_at(day)?.1;
    }
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;
    let mapping = load_classification_snapshot_in_tx(&mut tx).await?;
    let mut values = BTreeMap::<String, Series>::new();
    let mut appearance = BTreeMap::new();
    let mut add = |key: String, name: String, start: i64, duration: i64| {
        if duration <= 0 || start < from || start >= to {
            return;
        }
        let index = days.partition_point(|d| *d <= start) - 1;
        let series = values.entry(key.clone()).or_insert_with(|| Series {
            key,
            name,
            daily: BTreeMap::new(),
            color: 0x8f98a8,
            custom_color: None,
        });
        *series.daily.entry(index).or_default() += duration;
    };
    let records = load_range_in_tx(&mut tx, from, to, &days, now)
        .await?
        .records;
    tx.commit().await.map_err(|e| e.to_string())?;
    let mut add_span = |key: String, name: String, start: i64, end: i64| {
        let mut a = start.max(from);
        let end = end.min(to);
        while a < end {
            let i = days.partition_point(|d| *d <= a);
            let b = days.get(i).copied().unwrap_or(to).min(end);
            add(key.clone(), name.clone(), a, b - a);
            a = b;
        }
    };
    for r in records {
        if r.anonymous {
            add_span(
                ANONYMOUS_ACTIVITY_KEY.into(),
                crate::text(locale, "common.anonymousActivity"),
                r.start_time,
                r.end_time,
            );
            continue;
        }
        let Some(cat) = mapping.resolve_tracked_session_category(&r.exe_name) else {
            continue;
        };
        let (key, name) = if kind == SeriesKind::Category {
            appearance.insert(
                cat.id.clone(),
                (
                    super::today::parse_color(&cat.color).unwrap_or(0x8f98a8),
                    None,
                ),
            );
            (cat.id, cat.label)
        } else {
            let key = mapping.app_owner(&r.exe_name);
            let (custom, color) = mapping.app_appearance(&key);
            let custom_color = color.and_then(super::today::parse_color);
            let fallback = if cat.id == "other" {
                crate::color::app_color(&key)
            } else {
                super::today::parse_color(&cat.color).unwrap_or(0x8f98a8)
            };
            appearance.insert(key.clone(), (fallback, custom_color));
            let name = custom
                .unwrap_or_else(|| {
                    if key.eq_ignore_ascii_case(&r.exe_name) && !r.app_name.is_empty() {
                        &r.app_name
                    } else {
                        key.trim_end_matches(".exe")
                    }
                })
                .to_owned();
            (key, name)
        };
        add_span(key, name, r.start_time.max(from), r.end_time);
    }
    let mut series: Vec<_> = values.into_values().collect();
    for series in &mut series {
        if let Some((color, custom)) = appearance.remove(&series.key) {
            series.color = color;
            series.custom_color = custom;
        }
    }
    series.sort_by_cached_key(|s| std::cmp::Reverse(s.daily.values().sum::<i64>()));
    Ok(Trends {
        earliest,
        days,
        series,
    })
}
