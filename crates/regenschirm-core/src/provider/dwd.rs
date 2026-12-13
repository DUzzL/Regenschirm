//! Deutscher Wetterdienst (DWD) provider: Bright Sky weather/alerts/
//! radar plus the DWD Open-Data modules (NINA civil alerts, storms,
//! warning map, pollen, UV, bioweather, forest-fire danger, regional
//! text report) that Regenschirm has always used. The facade in
//! `provider/mod.rs` routes German coordinates here.

use crate::api::{ApiResult, AlertsResponse, CurrentResponse, WeatherResponse};
use crate::biowetter::BiowetterReport;
use crate::cache::Cache;
use crate::fire_danger::FireDangerReport;
use crate::pollen::PollenReport;
use crate::radar::Nowcast;
use crate::report::DwdReport;
use crate::storms::StormData;
use crate::uv::DwdUvReport;
use crate::warning_map::WarningMap;
use chrono::{DateTime, Utc};

pub fn current_weather(lat: f64, lon: f64, tz: &str) -> ApiResult<CurrentResponse> {
    crate::api::brightsky_current_weather(lat, lon, tz)
}

pub fn weather(lat: f64, lon: f64, date: &str, last_date: &str, tz: &str) -> ApiResult<WeatherResponse> {
    crate::api::brightsky_weather(lat, lon, date, last_date, tz)
}

pub fn history_day(lat: f64, lon: f64, date: &str, last_date: &str, tz: &str) -> ApiResult<Option<WeatherResponse>> {
    crate::api::brightsky_weather_optional(lat, lon, date, last_date, tz)
}

/// DWD weather warnings plus BBK/NINA civil-protection warnings.
pub fn alerts(lat: f64, lon: f64, tz: &str) -> ApiResult<AlertsResponse> {
    crate::alerts::fetch_combined(lat, lon, tz)
}

pub fn rain_nowcast(lat: f64, lon: f64, distance: u32, date: &str, last_date: &str, tz: &str, now: DateTime<Utc>) -> ApiResult<Option<Nowcast>> {
    let resp = crate::api::radar(lat, lon, distance, date, last_date, tz)?;
    Ok(crate::radar::samples_from_response(&resp, lat, lon, now)
        .and_then(|samples| crate::radar::nowcast_from_samples(samples, now)))
}

pub fn storms(lat: f64, lon: f64, now: DateTime<Utc>) -> ApiResult<StormData> {
    crate::storms::fetch(lat, lon, now)
}

pub fn storms_local(lat: f64, lon: f64, now: DateTime<Utc>) -> ApiResult<StormData> {
    crate::storms::fetch_local(lat, lon, now)
}

pub fn warning_map(lat: f64, lon: f64, now: DateTime<Utc>) -> ApiResult<WarningMap> {
    crate::warning_map::fetch(lat, lon, now)
}

pub fn official_uv(lat: f64, lon: f64) -> ApiResult<Option<DwdUvReport>> {
    crate::uv::fetch(lat, lon)
}

pub fn pollen(lat: f64, lon: f64) -> ApiResult<Option<PollenReport>> {
    crate::pollen::fetch(lat, lon)
}

pub fn biowetter(lat: f64, lon: f64) -> ApiResult<Option<BiowetterReport>> {
    crate::biowetter::fetch(lat, lon)
}

pub fn fire_danger(cache: &Cache, lat: f64, lon: f64) -> ApiResult<Option<FireDangerReport>> {
    crate::fire_danger::fetch(cache, lat, lon)
}

pub fn report(lat: f64, lon: f64, state: Option<&str>) -> ApiResult<Option<DwdReport>> {
    crate::report::fetch(lat, lon, state)
}
