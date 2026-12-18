//! Weather-provider routing: which national service (or the Open-Meteo
//! fallback) serves a location, and which Regenschirm features it can
//! honestly provide there. Frontends gate fetches and UI on
//! `Capabilities` instead of guessing from missing data.

pub mod anm;
pub mod arso;
pub mod chmi;
pub mod dhmz;
pub mod dmi;
pub mod dpc;
pub mod dwd;
pub mod eccc;
pub mod ilmateenistus;
pub mod imo;
pub mod rmi;
pub(crate) mod emma;
pub mod fmi;
pub mod meteoswiss;
pub mod met_eireann;
pub mod imgw;
pub mod geo;
pub mod geo_regions;
pub mod geosphere;
pub mod hko;
pub(crate) mod http_cache;
pub mod lhmt;
pub mod metno;
pub(crate) mod meteoalarm;
pub mod meteolux;
pub mod nea;
pub mod nws;
pub mod open_meteo;
pub(crate) mod projection;
pub(crate) mod xml;
pub mod smhi;

pub use crate::api::reset_brightsky_backoff;

mod attribution;
mod capabilities;
mod fetch;
mod id;
mod time;

#[cfg(test)]
mod tests;

pub use attribution::{active_attribution, attribution, UsedSources};
pub use capabilities::{capabilities, capabilities_for, Capabilities};
pub use fetch::{
    alerts, alerts_cached, biowetter, cached_alerts, current_weather, fire_danger, flood,
    history_day, official_uv, pollen, radar_frames, rain_nowcast, report, storms, storms_local,
    supports_official_uv, warning_map, warning_region_changed, weather,
};
pub use id::{resolve, ProviderId};
pub use time::{local_date, place_offset};
pub(crate) use fetch::{current_icon, current_icon_at, wms_mercator_box};
pub(crate) use http_cache::cached_get_bytes;
pub(crate) use time::{
    is_eu_dst, is_solar_day_ts, local_date_offset, local_offset, local_stamp,
    to_local_dt, to_local_rfc3339,
};

use chrono::{DateTime, Utc};
use serde::Deserialize;
use std::collections::HashMap;

/// Run `work` over `items` on at most `workers` threads and keep input order.
/// Radar providers otherwise spawn 12–30 simultaneous downloads at once.
pub fn map_ordered<T: Sync, R: Send>(
    items: &[T],
    workers: usize,
    work: impl Fn(&T) -> R + Sync,
) -> Vec<R> {
    if items.is_empty() {
        return Vec::new();
    }
    let workers = workers.max(1).min(items.len());
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results: Vec<std::sync::Mutex<Option<R>>> =
        (0..items.len()).map(|_| std::sync::Mutex::new(None)).collect();
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if i >= items.len() {
                    break;
                }
                let value = work(&items[i]);
                if let Ok(mut slot) = results[i].lock() {
                    *slot = Some(value);
                }
            });
        }
    });
    results.into_iter().filter_map(|slot| slot.into_inner().ok().flatten()).collect()
}

/// Validate a provider-supplied URL against a fixed base prefix. Rejects
/// other hosts, path traversal and backslashes so remote JSON cannot steer
/// requests to internal addresses or different paths.
pub(crate) fn trusted_provider_url(base: &str, url: &str) -> bool {
    let Some(rest) = url.strip_prefix(base) else { return false };
    rest.starts_with('/')
        && !rest.contains("..")
        && !rest.contains('\\')
        && !rest.bytes().any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
}

/// Provider-supplied path identifiers (NWS grid/station ids, IMGW gauge ids)
/// must be plain ASCII alphanumerics before they are interpolated into a URL.
pub(crate) fn valid_path_id(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// Station pressure at `elevation` m reduced to mean sea level using the
/// barometric formula with the observed (or standard) temperature.
pub(crate) fn sea_level_pressure(pressure: f64, elevation: f64, temp_c: Option<f64>) -> f64 {
    let t_k = temp_c.unwrap_or(15.0) + 273.15;
    (pressure * (9.80665 * elevation / (287.05 * t_k)).exp()).clamp(850.0, 1100.0)
}

/// Magnus dew point (°C) from temperature and relative humidity in percent.
/// `None` unless humidity is above zero and the result is finite.
pub(crate) fn dew_point_c(temp: Option<f64>, humidity: Option<f64>) -> Option<f64> {
    let (t, r) = (temp?, humidity?);
    if !(r > 0.0) {
        return None;
    }
    let a = (r / 100.0).ln() + 17.27 * t / (237.7 + t);
    let d = 237.7 * a / (17.27 - a);
    d.is_finite().then_some(d)
}

pub(crate) fn fnv1a_id(s: &str) -> i64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    (h & 0x7fff_ffff_ffff_ffff) as i64
}

/// Map an icon name (e.g. `rain`, `partly-cloudy-night`) back to its
/// canonical condition key for provider daily rows.
pub(crate) fn condition_from_icon(icon: Option<&str>) -> Option<String> {
    let icon = icon?;
    let condition = if icon.contains("thunder") {
        "thunderstorm"
    } else if icon.contains("rain") {
        "rain"
    } else if icon.contains("snow") {
        "snow"
    } else if icon.contains("sleet") {
        "sleet"
    } else if icon.contains("hail") {
        "hail"
    } else if icon == "fog" {
        "fog"
    } else {
        "dry"
    };
    Some(condition.to_string())
}

/// Prepend today's row from the hourly records when a provider's daily
/// forecast starts tomorrow (e.g. after the afternoon issuance update).
pub(crate) fn ensure_today_daily(
    mut daily: Vec<crate::api::DailyForecast>,
    records: &[crate::api::WeatherRecord],
    lat: f64,
    lon: f64,
    now: DateTime<Utc>,
) -> Vec<crate::api::DailyForecast> {
    let today = local_date(lat, lon, now);
    let today_str = today.to_string();
    if daily.iter().any(|d| d.date == today_str) {
        return daily;
    }
    if let Some(day) = crate::daily::aggregate(records)
        .into_iter()
        .find(|d| d.date == today)
    {
        let icon = day.icon.clone();
        daily.insert(
            0,
            crate::api::DailyForecast {
                date: today_str,
                tmin: day.tmin,
                tmax: day.tmax,
                precipitation: day.precip_known.then_some(day.precip_sum),
                precipitation_q10: None,
                precipitation_q90: None,
                sunshine_min: day.sunshine_min,
                condition: condition_from_icon(icon.as_deref()),
                icon,
            },
        );
    }
    daily
}

/// Shared precipitation/cloud icon for the OGC-EDR providers (DMI, FMI).
pub(crate) fn forecast_icon_from_metrics(
    temp_c: Option<f64>,
    precip: Option<f64>,
    cloud_pct: Option<f64>,
    ts: &str,
    lon: f64,
) -> (String, String) {
    let day = is_solar_day_ts(ts, lon);
    if precip.unwrap_or(0.0) > 0.05 {
        return if temp_c.unwrap_or(10.0) < 1.0 {
            ("snow".into(), "snow".into())
        } else {
            ("rain".into(), "rain".into())
        };
    }
    match cloud_pct.unwrap_or(50.0) {
        c if c >= 90.0 => ("dry".into(), "cloudy".into()),
        c if c >= 40.0 => (
            "dry".into(),
            if day { "partly-cloudy-day" } else { "partly-cloudy-night" }.into(),
        ),
        _ => (
            "dry".into(),
            if day { "clear-day" } else { "clear-night" }.into(),
        ),
    }
}

// ---- shared OGC EDR CoverageJSON shape (DMI + FMI) ----

#[derive(Debug, Deserialize)]
pub(crate) struct CovResp {
    #[serde(default)]
    pub(crate) domain: CovDomain,
    #[serde(default)]
    pub(crate) ranges: HashMap<String, CovRange>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct CovDomain {
    #[serde(default)]
    pub(crate) axes: CovAxes,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct CovAxes {
    #[serde(default)]
    pub(crate) t: CovAxis,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct CovAxis {
    #[serde(default)]
    pub(crate) values: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CovRange {
    #[serde(default)]
    pub(crate) values: Vec<Option<f64>>,
}

pub(crate) fn cov_series<'a>(resp: &'a CovResp, name: &str) -> &'a [Option<f64>] {
    resp.ranges.get(name).map(|r| r.values.as_slice()).unwrap_or(&[])
}

pub(crate) fn cov_at(data: &[Option<f64>], i: usize) -> Option<f64> {
    data.get(i).copied().flatten()
}
