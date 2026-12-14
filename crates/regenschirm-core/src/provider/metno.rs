//! MET Norway client (api.met.no): Locationforecast, Nowcast and
//! MetAlerts. Strict ToS caching: the `Expires` header is honoured and
//! stale entries revalidate with `If-Modified-Since`; coordinates are
//! truncated to 4 decimals on every request.
//!
//! shortcut: radar is not served (the LCC parameters of the Radar 2.0
//! images are not published, so overlays could not be georeferenced
//! correctly); the 2-hour Nowcast API covers the rain-nowcast feature.

use crate::api::{
    ApiResult, CurrentResponse, CurrentWeather, WeatherRecord, WeatherResponse,
    WeatherSource,
};
use crate::radar::{Nowcast, nowcast_from_samples};
use crate::provider::ProviderId;
use crate::warning_map::{WarningArea, WarningMap};
use chrono::{DateTime, Duration, Utc};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

const BASE: &str = "https://api.met.no/weatherapi";

// ---- ToS-compliant HTTP cache ----

struct CacheEntry {
    expires_at: Instant,
    last_modified: Option<String>,
    body: String,
}

static HTTP_CACHE: OnceLock<Mutex<HashMap<String, CacheEntry>>> = OnceLock::new();
const MAX_HTTP_CACHE: usize = 64;

fn http_date_to_instant(s: &str) -> Option<Instant> {
    let dt = DateTime::parse_from_rfc2822(s).ok()?
        .with_timezone(&Utc);
    let delta = dt.signed_duration_since(Utc::now());
    let secs = delta.num_seconds();
    Some(Instant::now() + Duration::seconds(secs.max(60)).to_std().ok()?)
}

fn cached_get(url: &str) -> ApiResult<String> {
    let cell = HTTP_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let (cached_body, last_modified) = {
        let guard = cell.lock().unwrap();
        match guard.get(url) {
            Some(e) if e.expires_at > Instant::now() => return Ok(e.body.clone()),
            Some(e) => (Some(e.body.clone()), e.last_modified.clone()),
            None => (None, None),
        }
    };
    let mut req = crate::api::http_agent().get(url);
    if let Some(lm) = &last_modified {
        req = req.header("If-Modified-Since", lm.as_str());
    }
    let mut resp = req
        .call()
        .map_err(|e| format!("request failed: {e}"))?;
    if resp.status().as_u16() == 304 {
        if let Some(body) = cached_body {
            // Refresh expiry from the 304 response when offered.
            let expires = resp.headers().get("Expires")
                .and_then(|v| v.to_str().ok())
                .and_then(http_date_to_instant)
                .unwrap_or_else(|| Instant::now() + Duration::seconds(600).to_std().unwrap());
            if let Some(entry) = cell.lock().unwrap().get_mut(url) {
                entry.expires_at = expires;
            }
            return Ok(body);
        }
        return Err("request failed: 304 without cache".into());
    }
    let expires_hdr = resp.headers().get("Expires")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());
    let lastmod_hdr = resp.headers().get("Last-Modified")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());
    let body = resp.body_mut()
        .with_config()
        .limit(10 * 1024 * 1024)
        .lossy_utf8(true)
        .read_to_string()
        .map_err(|e| format!("read failed: {e}"))?;
    let expires = expires_hdr.as_deref()
        .and_then(http_date_to_instant)
        .unwrap_or_else(|| Instant::now() + Duration::seconds(600).to_std().unwrap());
    {
        let mut map = cell.lock().unwrap();
        if map.len() >= MAX_HTTP_CACHE {
            map.retain(|_, entry| entry.expires_at > Instant::now());
            if map.len() >= MAX_HTTP_CACHE {
                map.clear();
            }
        }
        map.insert(url.to_string(), CacheEntry {
            expires_at: expires,
            last_modified: lastmod_hdr,
            body: body.clone(),
        });
    }
    Ok(body)
}

#[cfg(test)]
fn expire_cached(url: &str) {
    let cell = HTTP_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(entry) = cell.lock().unwrap().get_mut(url) {
        entry.expires_at = Instant::now();
    }
}

fn latlon_parts(lat: f64, lon: f64) -> (String, String) {
    (format!("{lat:.4}"), format!("{lon:.4}"))
}

// ---- Locationforecast ----

#[derive(Debug, Deserialize)]
struct FcResp {
    #[serde(default)]
    properties: FcProps,
}

#[derive(Debug, Default, Deserialize)]
struct FcProps {
    #[serde(default)]
    timeseries: Vec<FcStep>,
}

#[derive(Debug, Deserialize)]
struct FcStep {
    #[serde(default)]
    time: String,
    #[serde(default)]
    data: FcData,
}

#[derive(Debug, Default, Deserialize)]
struct FcData {
    #[serde(default)]
    instant: Option<FcInstant>,
    #[serde(default, rename = "next_1_hours")]
    next_1: Option<FcBlock>,
    #[serde(default, rename = "next_6_hours")]
    next_6: Option<FcBlock>,
    #[serde(default, rename = "next_12_hours")]
    next_12: Option<FcBlock>,
}

#[derive(Debug, Deserialize)]
struct FcInstant {
    #[serde(default)]
    details: FcDetails,
}

#[derive(Debug, Default, Deserialize)]
struct FcDetails {
    #[serde(default)]
    air_temperature: Option<f64>,
    #[serde(default)]
    dew_point_temperature: Option<f64>,
    #[serde(default)]
    relative_humidity: Option<f64>,
    #[serde(default)]
    air_pressure_at_sea_level: Option<f64>,
    #[serde(default)]
    cloud_area_fraction: Option<f64>,
    #[serde(default)]
    wind_from_direction: Option<f64>,
    #[serde(default)]
    wind_speed: Option<f64>,
    #[serde(default)]
    wind_speed_of_gust: Option<f64>,
    #[serde(default)]
    precipitation_rate: Option<f64>,
}

#[derive(Debug, Deserialize)]
struct FcBlock {
    #[serde(default)]
    summary: Option<FcSummary>,
    #[serde(default)]
    details: Option<FcBlockDetails>,
}

#[derive(Debug, Deserialize)]
struct FcSummary {
    #[serde(default)]
    symbol_code: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct FcBlockDetails {
    #[serde(default)]
    precipitation_amount: Option<f64>,
    #[serde(default)]
    probability_of_precipitation: Option<f64>,
}

fn symbol_to_icon(symbol: &str) -> (String, String) {
    let night = symbol.ends_with("_night");
    let stem = symbol.trim_end_matches("_day").trim_end_matches("_night");
    let clear = if night { "clear-night" } else { "clear-day" };
    let partly = if night { "partly-cloudy-night" } else { "partly-cloudy-day" };
    let (condition, icon): (&str, &str) = if stem.contains("thunder") {
        ("thunderstorm", "thunderstorm")
    } else if stem.contains("hail") {
        ("hail", "hail")
    } else if stem.contains("sleet") {
        ("sleet", "sleet")
    } else if stem.contains("snow") {
        ("snow", "snow")
    } else if stem.contains("rain") || stem.contains("shower") {
        ("rain", "rain")
    } else if stem.contains("fog") {
        ("fog", "fog")
    } else if stem == "clearsky" {
        ("dry", clear)
    } else if stem.contains("partly") || stem.contains("lightcloudy") {
        ("dry", partly)
    } else {
        ("dry", "cloudy")
    };
    (condition.to_string(), icon.to_string())
}

fn step_record(step: &FcStep, lat: f64, lon: f64) -> WeatherRecord {
    let d = step.data.instant.as_ref().map(|i| &i.details);
    let block1 = step.data.next_1.as_ref();
    let block6 = step.data.next_6.as_ref();
    let (precip, prob) = match (block1, block6) {
        (Some(b), _) => (
            b.details.as_ref().and_then(|x| x.precipitation_amount),
            b.details.as_ref().and_then(|x| x.probability_of_precipitation),
        ),
        (None, Some(b)) => (
            b.details.as_ref().and_then(|x| x.precipitation_amount).map(|a| a / 6.0),
            b.details.as_ref().and_then(|x| x.probability_of_precipitation),
        ),
        _ => (None, None),
    };
    let symbol = block1.and_then(|b| b.summary.as_ref()).and_then(|s| s.symbol_code.as_deref())
        .or_else(|| block6.and_then(|b| b.summary.as_ref()).and_then(|s| s.symbol_code.as_deref()))
        .or_else(|| step.data.next_12.as_ref().and_then(|b| b.summary.as_ref()).and_then(|s| s.symbol_code.as_deref()))
        .unwrap_or("cloudy");
    let (condition, icon) = symbol_to_icon(symbol);
    WeatherRecord {
        timestamp: crate::provider::to_local_rfc3339(&step.time, ProviderId::MetNo, lat, lon),
        temperature: d.and_then(|x| x.air_temperature),
        precipitation: precip,
        precipitation_probability: prob,
        relative_humidity: d.and_then(|x| x.relative_humidity),
        condition: Some(condition),
        icon: Some(icon),
        solar: None,
        sunshine: None,
        wind_speed: d.and_then(|x| x.wind_speed).map(|w| w * 3.6),
        wind_direction: d.and_then(|x| x.wind_from_direction),
        wind_gust_speed: d.and_then(|x| x.wind_speed_of_gust).map(|w| w * 3.6),
    }
}

fn parse_locationforecast(body: &str) -> ApiResult<Vec<FcStep>> {
    let resp: FcResp = serde_json::from_str(body).map_err(|e| format!("parse failed: {e}"))?;
    Ok(resp.properties.timeseries)
}

pub fn weather(lat: f64, lon: f64) -> ApiResult<WeatherResponse> {
    let (la, lo) = latlon_parts(lat, lon);
    let body = cached_get(&format!(
        "{BASE}/locationforecast/2.0/complete?lat={la}&lon={lo}"
    ))?;
    let steps = parse_locationforecast(&body)?;
    Ok(WeatherResponse {
        weather: steps.iter().map(|step| step_record(step, lat, lon)).collect(),
        fallback: false,
    })
}

pub fn current_weather(lat: f64, lon: f64) -> ApiResult<CurrentResponse> {
    let (la, lo) = latlon_parts(lat, lon);
    let body = cached_get(&format!(
        "{BASE}/locationforecast/2.0/complete?lat={la}&lon={lo}"
    ))?;
    let steps = parse_locationforecast(&body)?;
    let now = Utc::now();
    let step = steps.iter()
        .rev()
        .find(|s| crate::api::parse_ts(&s.time).is_some_and(|t| t.with_timezone(&Utc) <= now))
        .or_else(|| steps.first())
        .ok_or("empty locationforecast")?;
    let rec = step_record(step, lat, lon);
    let d = step.data.instant.as_ref().map(|i| &i.details);
    Ok(CurrentResponse {
        weather: CurrentWeather {
            timestamp: rec.timestamp,
            source_id: None,
            icon: rec.icon,
            condition: rec.condition,
            temperature: d.and_then(|x| x.air_temperature),
            dew_point: d.and_then(|x| x.dew_point_temperature),
            relative_humidity: d.and_then(|x| x.relative_humidity),
            pressure_msl: d.and_then(|x| x.air_pressure_at_sea_level),
            visibility: None,
            cloud_cover: d.and_then(|x| x.cloud_area_fraction),
            precipitation_60: rec.precipitation,
            sunshine_60: None,
            solar_60: None,
            wind_speed_10: rec.wind_speed,
            wind_direction_10: rec.wind_direction,
            wind_gust_speed_10: rec.wind_gust_speed,
        },
        sources: Vec::<WeatherSource>::new(),
        fallback: false,
    })
}

// ---- Nowcast (precipitation rate per 5-min step) ----

#[derive(Debug, Deserialize)]
struct NowcastResp {
    #[serde(default)]
    properties: NcProps,
}

#[derive(Debug, Default, Deserialize)]
struct NcProps {
    #[serde(default)]
    meta: Option<NcMeta>,
    #[serde(default)]
    timeseries: Vec<FcStep>,
}

#[derive(Debug, Deserialize)]
struct NcMeta {
    #[serde(default)]
    radar_coverage: Option<String>,
}

pub fn rain_nowcast(lat: f64, lon: f64, now: DateTime<Utc>) -> ApiResult<Option<Nowcast>> {
    let (la, lo) = latlon_parts(lat, lon);
    let body = cached_get(&format!(
        "{BASE}/nowcast/2.0/complete?lat={la}&lon={lo}"
    ))?;
    let resp: NowcastResp = serde_json::from_str(&body).map_err(|e| format!("parse failed: {e}"))?;
    if resp.properties.meta.as_ref()
        .and_then(|m| m.radar_coverage.as_deref())
        .is_some_and(|c| c != "ok") {
        return Ok(None);
    }
    Ok(nowcast_from_steps(&resp.properties.timeseries, lat, lon, now))
}

fn nowcast_from_steps(steps: &[FcStep], lat: f64, lon: f64, now: DateTime<Utc>) -> Option<Nowcast> {
    let mut samples = Vec::new();
    for s in steps {
        let ts = crate::api::parse_ts(&s.time)
            .map(|p| crate::provider::to_local_dt(p.with_timezone(&Utc), ProviderId::MetNo, lat, lon))?;
        if ts.with_timezone(&Utc) < now - Duration::minutes(30) {
            continue;
        }
        let rate = s.data.instant.as_ref()
            .and_then(|i| i.details.precipitation_rate)
            .unwrap_or(0.0);
        // mm/h for 5 min -> DWD sample units (0.01 mm / 5 min).
        samples.push((ts, (rate * 100.0 / 12.0).round() as i16));
    }
    if samples.len() < 2 {
        return None;
    }
    nowcast_from_samples(samples, now)
}

// ---- MetAlerts ----

#[derive(Debug, Deserialize)]
struct AlertsResp {
    #[serde(default)]
    features: Vec<serde_json::Value>,
}

fn severity_of(s: &str) -> String {
    match s.to_ascii_lowercase().as_str() {
        "extreme" => "extreme".into(),
        "severe" => "severe".into(),
        "moderate" => "moderate".into(),
        _ => "minor".into(),
    }
}

fn fetch_alert_features() -> ApiResult<Vec<serde_json::Value>> {
    let body = cached_get(&format!("{BASE}/metalerts/2.0/current.json"))?;
    let resp: AlertsResp = serde_json::from_str(&body).map_err(|e| format!("parse failed: {e}"))?;
    Ok(resp.features)
}

fn feature_interval(f: &serde_json::Value, lat: f64, lon: f64) -> (String, Option<String>) {
    let interval = f.get("when").and_then(|w| w.get("interval"));
    let get = |i: usize| interval
        .and_then(|v| v.as_array())
        .and_then(|a| a.get(i))
        .and_then(|v| v.as_str());
    (
        get(0)
            .map(|ts| crate::provider::to_local_rfc3339(ts, ProviderId::MetNo, lat, lon))
            .unwrap_or_default(),
        get(1).map(|ts| crate::provider::to_local_rfc3339(ts, ProviderId::MetNo, lat, lon)),
    )
}

pub fn alerts(lat: f64, lon: f64) -> ApiResult<crate::api::AlertsResponse> {
    let features = fetch_alert_features()?;
    let mut out = Vec::new();
    for f in &features {
        let polys = crate::warning_map::geojson_polygons(f);
        if !polys.is_empty() && !crate::warning_map::point_in_polys(lat, lon, &polys) {
            continue;
        }
        let p = f.get("properties").cloned().unwrap_or(serde_json::Value::Null);
        let get_str = |k: &str| p.get(k).and_then(|v| v.as_str()).map(|s| s.to_string());
        let id_str = get_str("id").unwrap_or_default();
        let (onset, expires) = feature_interval(f, lat, lon);
        out.push(crate::api::Alert {
            id: crate::provider::fnv1a_id(&id_str),
            severity: Some(severity_of(&get_str("severity").unwrap_or_default())),
            onset,
            expires,
            event_de: None,
            event_en: get_str("event"),
            headline_de: None,
            headline_en: get_str("title"),
            description_de: None,
            description_en: get_str("description"),
            instruction_de: None,
            instruction_en: get_str("instruction"),
            source: crate::api::AlertSource::Dwd,
            is_civil: Some(false),
            alert_source_label: Some("MET Norway".to_string()),
            external_id: Some(id_str),
            area_desc: get_str("area"),
            sender_name: Some("MET Norway".to_string()),
            is_cancel: false,
        });
    }
    Ok(crate::api::AlertsResponse {
        alerts: out,
        location: None,
        civil_failed: false,
    })
}

pub fn warning_map(lat: f64, lon: f64) -> ApiResult<WarningMap> {
    let features = fetch_alert_features()?;
    let mut areas = Vec::new();
    for f in &features {
        let polys = crate::warning_map::geojson_polygons(f);
        if polys.is_empty() {
            continue;
        }
        let p = f.get("properties").cloned().unwrap_or(serde_json::Value::Null);
        let get_str = |k: &str| p.get(k).and_then(|v| v.as_str()).map(|s| s.to_string());
        let severity = severity_of(&get_str("severity").unwrap_or_default());
        let (r, g, b) = crate::alerts::severity_color(Some(&severity));
        let (_, expires) = feature_interval(f, lat, lon);
        areas.push(WarningArea {
            event: get_str("event").unwrap_or_default(),
            severity,
            color: (r, g, b),
            headline: get_str("title").unwrap_or_default(),
            description: get_str("description").unwrap_or_default(),
            instruction: get_str("instruction"),
            expires,
            polygons: polys,
        });
    }
    areas.sort_by_key(|a| crate::alerts::severity_rank(Some(&a.severity)));
    Ok(WarningMap { areas })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_locationforecast_fixture() {
        let body = include_str!("../../../../tests/fixtures/metno_locationforecast.json");
        let steps = parse_locationforecast(body).unwrap();
        assert!(steps.len() > 24);
        let recs: Vec<_> = steps.iter().map(|s| step_record(s, 59.91, 10.75)).collect();
        assert!(recs.iter().any(|r| r.temperature.is_some()));
        assert!(recs.iter().all(|r| r.icon.as_deref().is_some_and(|i| !i.is_empty())));
        assert!(recs[0].timestamp.ends_with("+01:00") || recs[0].timestamp.ends_with("+02:00"));
        // MET Norway already sends percent; nothing may exceed 100.
        assert!(recs.iter().filter_map(|r| r.precipitation_probability)
            .all(|p| (0.0..=100.0).contains(&p)));
        assert!(recs.iter().filter_map(|r| r.precipitation_probability).any(|p| p > 1.0));
        assert_eq!(symbol_to_icon("clearsky_day").1, "clear-day");
        assert_eq!(symbol_to_icon("partlycloudy_night").1, "partly-cloudy-night");
        assert_eq!(symbol_to_icon("heavyrainshowers_day").0, "rain");
        assert_eq!(symbol_to_icon("lightsnowshowers_day").0, "snow");
    }

    #[test]
    fn parses_nowcast_fixture() {
        let body = include_str!("../../../../tests/fixtures/metno_nowcast.json");
        let resp: NowcastResp = serde_json::from_str(body).unwrap();
        assert_eq!(resp.properties.meta.as_ref().and_then(|m| m.radar_coverage.as_deref()), Some("ok"));
        let now = resp.properties.timeseries.first()
            .and_then(|s| crate::api::parse_ts(&s.time))
            .map(|t| t.with_timezone(&Utc))
            .unwrap();
        assert!(nowcast_from_steps(&resp.properties.timeseries, 59.91, 10.75, now).is_some());
    }

    #[test]
    fn parses_metalerts_fixture() {
        let body = include_str!("../../../../tests/fixtures/metno_alerts.json");
        let resp: AlertsResp = serde_json::from_str(body).unwrap();
        let f = &resp.features[0];
        assert!(!crate::warning_map::geojson_polygons(f).is_empty());
        let (onset, expires) = feature_interval(f, 61.2, 25.0);
        assert!(!onset.is_empty());
        assert!(expires.is_some());
        assert!(onset.ends_with("+01:00") || onset.ends_with("+02:00"), "{onset}");
    }

    #[test]
    fn coords_truncate_to_four_decimals() {
        assert_eq!(latlon_parts(59.91395, 10.75224), ("59.9139".into(), "10.7522".into()));
        assert!(http_date_to_instant("Wed, 21 Oct 2015 07:28:00 GMT").is_some());
    }

    #[test]
    fn cache_reuses_expires_and_revalidates_with_304() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for i in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    if stream.read(&mut byte).unwrap_or(0) == 0 { break; }
                    head.push(byte[0]);
                }
                let request = String::from_utf8_lossy(&head).to_ascii_lowercase();
                assert_eq!(i == 1, request.contains("if-modified-since"));
                if i == 0 {
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\nLast-Modified: Wed, 21 Oct 2015 07:28:00 GMT\r\nExpires: Wed, 21 Oct 2099 07:28:00 GMT\r\nConnection: close\r\n\r\npayload",
                    );
                } else {
                    let _ = stream.write_all(
                        b"HTTP/1.1 304 Not Modified\r\nExpires: Wed, 21 Oct 2099 07:28:00 GMT\r\nConnection: close\r\n\r\n",
                    );
                }
            }
        });
        assert_eq!(cached_get(&url).unwrap(), "payload");
        // Still inside Expires: no second request.
        assert_eq!(cached_get(&url).unwrap(), "payload");
        expire_cached(&url);
        assert_eq!(cached_get(&url).unwrap(), "payload");
        server.join().unwrap();
    }
}
