//! 1991–2020 climate normals for today's context line.
//!
//! The 30-year daily archive (~350 KB) is fetched lazily once per place on a
//! rounded 0.1° grid and stored as an immutable 365-day lookup table in the
//! cache. Later visits only read the local file.

use crate::api::{ApiResult, get_json_url_limited};
use crate::cache::{Cache, write_atomic};
use crate::i18n::{tr, tr_fmt};
use crate::units::Units;
use chrono::{Datelike, NaiveDate};
use serde::{Deserialize, Serialize};

pub const ARCHIVE_URL: &str = "https://archive-api.open-meteo.com/v1/archive";
const BODY_LIMIT: u64 = 2 * 1024 * 1024;
const START_DATE: &str = "1991-01-01";
const END_DATE: &str = "2020-12-31";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Normals {
    /// 365 mean-temperature entries, index 0 = 1 January, 58 = 28 February
    /// (also used for 29 February).
    pub mean: Vec<Option<f64>>,
}

#[derive(Deserialize)]
struct ArchiveResponse {
    #[serde(default)]
    daily: ArchiveDaily,
}

#[derive(Default, Deserialize)]
struct ArchiveDaily {
    #[serde(default)]
    time: Vec<String>,
    #[serde(default)]
    temperature_2m_mean: Vec<Option<f64>>,
}

/// Zero-based day-of-year in a non-leap year; 29 February maps to 28 February.
pub fn day_index(date: NaiveDate) -> usize {
    const CUMULATIVE: [usize; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
    let month = date.month() as usize;
    let day = date.day() as usize;
    if month == 2 && day == 29 {
        return CUMULATIVE[1] + 27;
    }
    CUMULATIVE[month - 1] + day - 1
}

/// Builds the averaged 365-day table from daily archive rows. Leap days are
/// skipped so 28 February is averaged over the same 30-year window.
pub fn build_normals(archive: &str) -> ApiResult<Normals> {
    let resp: ArchiveResponse =
        serde_json::from_str(archive).map_err(|e| format!("parse failed: {e}"))?;
    normals_from_daily(resp.daily)
}

fn normals_from_daily(daily: ArchiveDaily) -> ApiResult<Normals> {
    let mut sums = vec![0.0f64; 365];
    let mut counts = vec![0u32; 365];
    for (i, date_text) in daily.time.iter().enumerate() {
        let Ok(date) = NaiveDate::parse_from_str(date_text, "%Y-%m-%d") else {
            continue;
        };
        if date.month() == 2 && date.day() == 29 {
            continue;
        }
        let idx = day_index(date);
        if let Some(v) = daily
            .temperature_2m_mean
            .get(i)
            .copied()
            .flatten()
            .filter(|v| v.is_finite())
        {
            sums[idx] += v;
            counts[idx] += 1;
        }
    }
    let normals = Normals {
        mean: (0..365)
            .map(|idx| (counts[idx] > 0).then(|| sums[idx] / counts[idx] as f64))
            .collect(),
    };
    if normals.mean.iter().all(|v| v.is_none()) {
        return Err("climate archive had no temperature values".to_string());
    }
    Ok(normals)
}

/// Cache key on a 0.1° grid (~11 km), matching the archive resolution.
pub fn cache_key(lat: f64, lon: f64) -> String {
    let round = |v: f64| {
        let r = (v * 10.0).round() / 10.0;
        if r == 0.0 { 0.0 } else { r }
    };
    format!("{:.1}_{:.1}", round(lat), round(lon))
}

fn cache_path(cache: &Cache, lat: f64, lon: f64) -> std::path::PathBuf {
    cache.data_dir().join(format!("climate_{}.json", cache_key(lat, lon)))
}

/// Read cached normals; any file whose table is not 365 entries counts as a miss.
pub fn load_cached(cache: &Cache, lat: f64, lon: f64) -> Option<Normals> {
    let bytes = std::fs::read(cache_path(cache, lat, lon)).ok()?;
    let normals: Normals = serde_json::from_slice(&bytes).ok()?;
    (normals.mean.len() == 365).then_some(normals)
}

pub fn save_cached(cache: &Cache, lat: f64, lon: f64, normals: &Normals) {
    // Best effort: a failed write only means the next visit refetches.
    if let Ok(json) = serde_json::to_vec(normals) {
        let _ = write_atomic(&cache_path(cache, lat, lon), &json);
    }
}

pub fn fetch(lat: f64, lon: f64) -> ApiResult<Normals> {
    let params = vec![
        ("latitude", lat.to_string()),
        ("longitude", lon.to_string()),
        ("start_date", START_DATE.to_string()),
        ("end_date", END_DATE.to_string()),
        ("daily", "temperature_2m_mean".to_string()),
        ("timezone", "auto".to_string()),
    ];
    let resp: ArchiveResponse = get_json_url_limited(ARCHIVE_URL, &params, BODY_LIMIT)?;
    normals_from_daily(resp.daily)
}

/// Cached normals or one lazy 30-year archive request per place.
pub fn load_or_fetch(cache: &Cache, lat: f64, lon: f64) -> ApiResult<Normals> {
    if let Some(normals) = load_cached(cache, lat, lon) {
        return Ok(normals);
    }
    let normals = fetch(lat, lon)?;
    save_cached(cache, lat, lon, &normals);
    Ok(normals)
}

/// One-line comparison of today's forecast mean against the 1991–2020 normal.
pub fn comparison_line(
    normals: &Normals,
    date: NaiveDate,
    forecast_mean_c: f64,
    units: &Units,
) -> Option<String> {
    let normal = normals.mean.get(day_index(date)).copied().flatten()?;
    if !normal.is_finite() || !forecast_mean_c.is_finite() {
        return None;
    }
    let delta = forecast_mean_c - normal;
    // Differences under 0.3 °C are called close instead of showing noisy decimals.
    if delta.abs() < 0.3 {
        return Some(tr("Close to the 1991–2020 average"));
    }
    let magnitude = units.temperature_delta(delta.abs());
    if delta > 0.0 {
        Some(tr_fmt(
            "{delta} warmer than the 1991–2020 average",
            &[("delta", &magnitude)],
        ))
    } else {
        Some(tr_fmt(
            "{delta} cooler than the 1991–2020 average",
            &[("delta", &magnitude)],
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units() -> Units {
        Units::from_keys("c", "kmh", "hpa", "mm", "m", false, false)
    }

    #[test]
    fn day_index_is_a_365_day_table_and_maps_leap_day() {
        assert_eq!(day_index(NaiveDate::from_ymd_opt(2026, 1, 1).unwrap()), 0);
        assert_eq!(day_index(NaiveDate::from_ymd_opt(2026, 12, 31).unwrap()), 364);
        let feb28 = day_index(NaiveDate::from_ymd_opt(2026, 2, 28).unwrap());
        assert_eq!(feb28, 58);
        assert_eq!(day_index(NaiveDate::from_ymd_opt(2024, 2, 29).unwrap()), feb28);
        let mar1 = day_index(NaiveDate::from_ymd_opt(2024, 3, 1).unwrap());
        assert_eq!(mar1, 59);
        assert_eq!(day_index(NaiveDate::from_ymd_opt(2026, 3, 1).unwrap()), mar1);
    }

    #[test]
    fn normals_average_the_years_and_skip_leap_days() {
        let json = include_str!("../../../tests/fixtures/open_meteo_climate.json");
        let normals = build_normals(json).expect("normals");
        assert_eq!(normals.mean.len(), 365);
        // Jan 1: (0 + 2) / 2 = 1.0; Jan 2: (4 + 6) / 2 = 5.0.
        assert_eq!(normals.mean[0], Some(1.0));
        assert_eq!(normals.mean[1], Some(5.0));
        // Feb 28 averages 10 and 12; Feb 29 (99) is skipped, not mixed in.
        assert_eq!(normals.mean[58], Some(11.0));
        // Mar 1 averages 20 and 24.
        assert_eq!(normals.mean[59], Some(22.0));
    }

    #[test]
    fn cache_key_rounds_to_a_tenth_degree_and_avoids_negative_zero() {
        assert_eq!(cache_key(52.52, 13.405), "52.5_13.4");
        assert_eq!(cache_key(52.48, 13.44), "52.5_13.4");
        assert_ne!(cache_key(52.52, 13.405), cache_key(52.56, 13.405));
        assert_eq!(cache_key(-0.04, -0.04), "0.0_0.0");
        let cache = Cache::new(
            std::env::temp_dir().join(format!("regenschirm-climate-test-{}", std::process::id())),
        );
        let normals = build_normals(include_str!(
            "../../../tests/fixtures/open_meteo_climate.json"
        ))
        .unwrap();
        save_cached(&cache, 52.52, 13.405, &normals);
        let loaded = load_cached(&cache, 52.48, 13.44).expect("cache hit on same 0.1° cell");
        assert_eq!(loaded.mean[0], Some(1.0));
        assert!(cache_path(&cache, 52.52, 13.405).ends_with("climate_52.5_13.4.json"));
        let _ = std::fs::remove_dir_all(cache.base_dir());
    }

    #[test]
    fn comparison_line_uses_delta_and_units() {
        let json = include_str!("../../../tests/fixtures/open_meteo_climate.json");
        let normals = build_normals(json).unwrap();
        let date = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
        // Normal is 1.0 °C; forecast mean 3.1 °C -> 2.1 °C warmer.
        let line = comparison_line(&normals, date, 3.1, &units()).unwrap();
        assert!(line.contains("2.1 °C warmer"), "{line}");
        let cool = comparison_line(&normals, date, -1.1, &units()).unwrap();
        assert!(cool.contains("2.1 °C cooler"), "{cool}");
        let close = comparison_line(&normals, date, 1.1, &units()).unwrap();
        assert_eq!(close, "Close to the 1991–2020 average");
        let f = Units::from_keys("f", "kmh", "hpa", "mm", "m", false, false);
        let warm_f = comparison_line(&normals, date, 2.0, &f).unwrap();
        assert!(warm_f.contains("1.8 °F warmer"), "{warm_f}");
    }

    #[test]
    #[ignore = "network: live Open-Meteo 30-year archive"]
    fn live_climate_archive() {
        let cache = Cache::new(std::env::temp_dir().join(format!(
            "regenschirm-climate-live-{}",
            std::process::id()
        )));
        let normals = load_or_fetch(&cache, 52.52, 13.405).expect("normals");
        assert_eq!(normals.mean.len(), 365);
        assert!(normals.mean[day_index(NaiveDate::from_ymd_opt(2026, 1, 1).unwrap())].unwrap() < 5.0);
        let _ = std::fs::remove_dir_all(cache.base_dir());
    }
}
