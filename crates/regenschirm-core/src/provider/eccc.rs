//! Environment and Climate Change Canada client (MSC GeoMet OGC API):
//! Citypage weather (current + hourly + 7-day half-day periods), weather
//! alerts with polygons, climate-daily history and GeoMet-WMS radar
//! (past composite + extrapolation nowcast).
//!
//! shortcut: daily periods carry no timestamps, so synthetic records are
//! placed at 15:00/23:00 UTC of the derived calendar date.

use crate::api::{
    ApiResult, CurrentResponse, CurrentWeather, WeatherRecord, WeatherResponse,
    WeatherSource, get_json_url_limited,
};
use crate::pollen::distance_km;
use crate::provider::ProviderId;
use crate::provider::nws::compass_deg_pub;
use crate::radar::{RadarFrameData, RadarFrames};
use crate::report::{ReportForecast, TextReport};
use crate::uv::OfficialUvReport;
use crate::warning_map::{WarningArea, WarningMap};
use chrono::{DateTime, Duration, NaiveDate, Timelike, Utc};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

const BASE: &str = "https://api.weather.gc.ca";
const BODY_LIMIT: u64 = 12 * 1024 * 1024;

// ---- bilingual value helpers ({en, fr} wrappers everywhere) ----

fn en_str(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Object(_) => v.get("en").and_then(en_str),
        _ => None,
    }
}

fn en_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.parse().ok(),
        Value::Object(_) => v.get("en").and_then(en_f64),
        _ => None,
    }
}

fn at<'a>(v: &'a Value, path: &[&str]) -> Option<&'a Value> {
    let mut cur = v;
    for key in path {
        cur = cur.get(*key)?;
    }
    Some(cur)
}

fn f_at(v: &Value, path: &[&str]) -> Option<f64> {
    en_f64(at(v, path)?)
}

fn s_at(v: &Value, path: &[&str]) -> Option<String> {
    en_str(at(v, path)?)
}

fn icon_from_text(text: &str, day: bool) -> (String, String) {
    let t = text.to_ascii_lowercase();
    let clear = if day { "clear-day" } else { "clear-night" };
    let partly = if day { "partly-cloudy-day" } else { "partly-cloudy-night" };
    if t.contains("thunder") {
        ("thunderstorm".into(), "thunderstorm".into())
    } else if t.contains("snow") || t.contains("blizzard") {
        ("snow".into(), "snow".into())
    } else if t.contains("sleet") || t.contains("freezing") || t.contains("ice pellet") {
        ("sleet".into(), "sleet".into())
    } else if t.contains("rain") || t.contains("shower") || t.contains("drizzle") {
        ("rain".into(), "rain".into())
    } else if t.contains("fog") || t.contains("mist") || t.contains("haze") {
        ("fog".into(), "fog".into())
    } else if t.contains("sunny") || t.contains("clear") {
        if t.contains("mainly") || t.contains("periods of sun") || t.contains("mix of sun") {
            ("dry".into(), partly.into())
        } else {
            ("dry".into(), clear.into())
        }
    } else if t.contains("cloudy") || t.contains("overcast") {
        if t.contains("mostly") || t.contains("mainly cloudy") {
            ("dry".into(), "cloudy".into())
        } else {
            ("dry".into(), partly.into())
        }
    } else {
        ("dry".into(), partly.into())
    }
}

fn is_day_at(ts: &str, lon: f64) -> bool {
    crate::provider::is_solar_day_ts(ts, lon)
}

// ---- Citypage (cached per rounded coordinate) ----

static CITYPAGE_CACHE: OnceLock<Mutex<HashMap<(i64, i64), (Instant, Value)>>> = OnceLock::new();
const MAX_CITYPAGE_CACHE: usize = 32;

fn citypage(lat: f64, lon: f64) -> ApiResult<Value> {
    let key = ((lat * 100.0).round() as i64, (lon * 100.0).round() as i64);
    let cell = CITYPAGE_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some((at, v)) = cell.lock().unwrap().get(&key) {
        if at.elapsed().as_secs() < 600 {
            return Ok(v.clone());
        }
    }
    // shortcut: ECCC ignores distance ordering and the site network is sparse,
    // so ask for a small box with a high limit and widen once; upgrade to a
    // nearest-site endpoint if the collection ever gains one.
    let mut features = features_near(lat, lon, 0.5)?;
    if features.is_empty() {
        features = features_near(lat, lon, 3.0)?;
    }
    let best = nearest_feature(&features, lat, lon).ok_or("no Citypage feature nearby")?;
    {
        let mut map = cell.lock().unwrap();
        if map.len() >= MAX_CITYPAGE_CACHE {
            map.retain(|_, (at, _)| at.elapsed().as_secs() < 600);
            if map.len() >= MAX_CITYPAGE_CACHE {
                map.clear();
            }
        }
        map.insert(key, (Instant::now(), best.clone()));
    }
    Ok(best)
}

fn features_near(lat: f64, lon: f64, radius: f64) -> ApiResult<Vec<Value>> {
    let resp: Value = get_json_url_limited(
        &format!("{BASE}/collections/citypageweather-realtime/items"),
        &[
            ("bbox", format!("{},{},{},{}", lon - radius, lat - radius, lon + radius, lat + radius)),
            ("f", "json".to_string()),
            ("lang", "en".to_string()),
            ("limit", "50".to_string()),
        ],
        BODY_LIMIT,
    )?;
    Ok(resp.get("features").and_then(|f| f.as_array()).cloned().unwrap_or_default())
}

/// Nearest citypage site; one without a current observation (no temperature)
/// loses against a nearby site that reports values.
fn nearest_feature(features: &[Value], lat: f64, lon: f64) -> Option<Value> {
    features.iter()
        .filter_map(|f| {
            let c = f.get("geometry")?.get("coordinates")?.as_array()?;
            let (flon, flat) = (c.first()?.as_f64()?, c.get(1)?.as_f64()?);
            let observed = f_at(f, &["properties", "currentConditions", "temperature", "value"]).is_some();
            Some(((flat - lat).powi(2) + (flon - lon).powi(2), !observed, f.clone()))
        })
        .min_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.total_cmp(&b.0)))
        .map(|(_, _, f)| f)
}

fn props(feature: &Value) -> &Value {
    feature.get("properties").unwrap_or(&Value::Null)
}

fn current_from_feature(feature: &Value, lat: f64, lon: f64) -> CurrentResponse {
    let p = props(feature);
    let cc = at(p, &["currentConditions"]).cloned().unwrap_or(Value::Null);
    let hourly0 = at(p, &["hourlyForecastGroup", "hourlyForecasts"])
        .and_then(|v| v.as_array())
        .and_then(|a| a.first().cloned());
    let (condition, icon) = match &hourly0 {
        Some(h) => {
            let text = s_at(h, &["condition"]).unwrap_or_default();
            let ts = s_at(h, &["timestamp"]).unwrap_or_default();
            icon_from_text(&text, is_day_at(&ts, lon))
        }
        None => (String::new(), String::new()),
    };
    let station_name = s_at(&cc, &["station", "value"]);
    let timestamp = s_at(&cc, &["timestamp"])
        .map(|ts| crate::provider::to_local_rfc3339(&ts, ProviderId::Eccc, lat, lon))
        .unwrap_or_else(|| crate::provider::to_local_dt(Utc::now(), ProviderId::Eccc, lat, lon).to_rfc3339());
    CurrentResponse {
        weather: CurrentWeather {
            timestamp,
            source_id: None,
            icon: Some(icon).filter(|s| !s.is_empty()),
            condition: Some(condition).filter(|s| !s.is_empty()),
            temperature: f_at(&cc, &["temperature", "value"]),
            dew_point: f_at(&cc, &["dewpoint", "value"]),
            relative_humidity: f_at(&cc, &["relativeHumidity", "value"]),
            pressure_msl: f_at(&cc, &["pressure", "value"]).map(|kpa| kpa * 10.0),
            visibility: f_at(&cc, &["visibility", "value"]),
            cloud_cover: None,
            precipitation_60: None,
            sunshine_60: None,
            solar_60: None,
            wind_speed_10: f_at(&cc, &["wind", "speed", "value"]),
            wind_direction_10: f_at(&cc, &["wind", "direction", "bearing", "value"])
                .or_else(|| s_at(&cc, &["wind", "direction", "value"]).and_then(|s| compass_deg_pub(&s))),
            wind_gust_speed_10: f_at(&cc, &["wind", "gust", "value"]),
        },
        sources: vec![WeatherSource {
            id: -1,
            station_name,
            height: None,
            distance: None,
        }],
        fallback: false,
    }
}

pub fn current_weather(lat: f64, lon: f64) -> ApiResult<CurrentResponse> {
    let feature = citypage(lat, lon)?;
    Ok(current_from_feature(&feature, lat, lon))
}

fn period_temp(period: &Value, class: &str) -> Option<f64> {
    let temps = at(period, &["temperatures", "temperature"])?.as_array()?;
    temps.iter()
        .find(|t| s_at(t, &["class"]).as_deref() == Some(class))
        .and_then(|t| f_at(t, &["value"]))
}

fn weather_from_feature(feature: &Value, lat: f64, lon: f64) -> Vec<WeatherRecord> {
    let p = props(feature);
    let mut records: Vec<WeatherRecord> = Vec::new();
    if let Some(hours) = at(p, &["hourlyForecastGroup", "hourlyForecasts"]).and_then(|v| v.as_array()) {
        for h in hours {
            let ts = s_at(h, &["timestamp"]).unwrap_or_default();
            let text = s_at(h, &["condition"]).unwrap_or_default();
            let (condition, icon) = icon_from_text(&text, is_day_at(&ts, lon));
            records.push(WeatherRecord {
                timestamp: crate::provider::to_local_rfc3339(&ts, ProviderId::Eccc, lat, lon),
                temperature: f_at(h, &["temperature", "value"]),
                precipitation: None,
                precipitation_probability: f_at(h, &["lop", "value"]),
                relative_humidity: None,
                condition: Some(condition),
                icon: Some(icon),
                solar: None,
                sunshine: None,
                wind_speed: f_at(h, &["wind", "speed", "value"]),
                wind_direction: s_at(h, &["wind", "direction", "value"]).and_then(|s| compass_deg_pub(&s)),
                wind_gust_speed: f_at(h, &["wind", "gust", "value"]),
            });
        }
    }
    // Half-day periods beyond today extend the outlook to 7 days. Evening
    // issuances start with "Tonight" (one period), morning issuances with
    // "Today" + "Tonight" (two), so the skip cannot be hardcoded.
    let fg_ts = s_at(p, &["forecastGroup", "timestamp"]).unwrap_or_default();
    let base_date = crate::api::parse_ts(&fg_ts)
        .map(|t| crate::provider::to_local_dt(t.with_timezone(&Utc), ProviderId::Eccc, lat, lon).date_naive())
        .or_else(|| NaiveDate::parse_from_str(fg_ts.get(..10).unwrap_or(""), "%Y-%m-%d").ok());
    if let (Some(base), Some(periods)) = (base_date,
        at(p, &["forecastGroup", "forecasts"]).and_then(|v| v.as_array()))
    {
        let first_is_night_only = periods.first().is_some_and(|per| {
            period_temp(per, "high").is_none() && period_temp(per, "low").is_some()
        });
        let skip = if first_is_night_only { 1 } else { 2 };
        let mut date = base + chrono::Duration::days(1);
        let synth = |period: &Value, date: NaiveDate, hour: u32, temp: Option<f64>| {
            let text = s_at(period, &["abbreviatedForecast", "textSummary"]).unwrap_or_default();
            let (condition, icon) = icon_from_text(&text, hour == 15);
            let wind0 = at(period, &["winds", "periods"])
                .and_then(|v| v.as_array())
                .and_then(|a| a.first());
            let off = crate::provider::local_date_offset(ProviderId::Eccc, lat, lon, &date.to_string());
            WeatherRecord {
                timestamp: crate::provider::local_stamp(&date.to_string(), hour, off),
                temperature: temp,
                precipitation: None,
                precipitation_probability: None,
                relative_humidity: f_at(period, &["relativeHumidity", "value"]),
                condition: Some(condition),
                icon: Some(icon),
                solar: None,
                sunshine: None,
                wind_speed: wind0.and_then(|w| f_at(w, &["speed", "value"])),
                wind_direction: wind0.and_then(|w| s_at(w, &["direction", "value"])).and_then(|s| compass_deg_pub(&s)),
                wind_gust_speed: wind0.and_then(|w| f_at(w, &["gust", "value"])),
            }
        };
        for period in periods.iter().skip(skip) {
            if period_temp(period, "high").is_some() {
                records.push(synth(period, date, 15, period_temp(period, "high")));
            }
            if period_temp(period, "low").is_some() {
                records.push(synth(period, date, 23, period_temp(period, "low")));
                date += chrono::Duration::days(1);
            }
        }
    }
    records
}

pub fn weather(lat: f64, lon: f64) -> ApiResult<WeatherResponse> {
    let feature = citypage(lat, lon)?;
    Ok(WeatherResponse { weather: weather_from_feature(&feature, lat, lon), fallback: false })
}

pub fn official_uv(lat: f64, lon: f64) -> ApiResult<Option<OfficialUvReport>> {
    let feature = citypage(lat, lon)?;
    Ok(uv_from_feature(&feature, lat, lon))
}

fn uv_from_feature(feature: &Value, lat: f64, lon: f64) -> Option<OfficialUvReport> {
    let p = props(feature);
    let hours = at(p, &["hourlyForecastGroup", "hourlyForecasts"]).and_then(|v| v.as_array())?;
    // ECCC sends UTC; slice the local wall-clock date so the Canadian
    // evening does not roll over into tomorrow's UTC day.
    let local_ts = |h: &Value| s_at(h, &["timestamp"])
        .map(|ts| crate::provider::to_local_rfc3339(&ts, ProviderId::Eccc, lat, lon));
    let today_str = hours.first()
        .and_then(|h| local_ts(h))
        .and_then(|t| t.get(..10).map(|s| s.to_string()));
    let uv_on = |date: &str| -> Option<u8> {
        hours.iter()
            .filter(|h| local_ts(h).is_some_and(|t| t.starts_with(date)))
            .filter_map(|h| f_at(h, &["uv", "index", "value"]))
            .fold(None::<f64>, |a, v| Some(a.unwrap_or(0.0).max(v)))
            .map(|v| v.round() as u8)
    };
    let today = today_str?;
    let today_uv = uv_on(&today)?;
    let date = NaiveDate::parse_from_str(&today, "%Y-%m-%d").ok();
    let tomorrow = date.and_then(|d| uv_on(&(d + chrono::Duration::days(1)).to_string()));
    let dayafter = date.and_then(|d| uv_on(&(d + chrono::Duration::days(2)).to_string()));
    Some(OfficialUvReport {
        last_update: s_at(p, &["lastUpdated"]).unwrap_or_default(),
        forecast_day: today,
        station: s_at(p, &["name"]).unwrap_or_default(),
        today: today_uv,
        tomorrow,
        dayafter,
    })
}

pub fn report(lat: f64, lon: f64) -> ApiResult<Option<TextReport>> {
    let feature = citypage(lat, lon)?;
    let p = props(&feature);
    let Some(periods) = at(p, &["forecastGroup", "forecasts"]).and_then(|v| v.as_array()) else {
        return Ok(None);
    };
    let texts: Vec<String> = periods.iter()
        .filter_map(|per| s_at(per, &["textSummary"]))
        .collect();
    if texts.is_empty() {
        return Ok(None);
    }
    let forecasts: Vec<ReportForecast> = periods.iter()
        .filter_map(|per| {
            let title = s_at(per, &["period", "textForecastName"]).unwrap_or_default();
            let text = s_at(per, &["cloudPrecip"]).or_else(|| s_at(per, &["textSummary"]))?;
            Some(ReportForecast { title, text })
        })
        .collect();
    Ok(Some(TextReport {
        region: s_at(p, &["region"]).unwrap_or_default(),
        area_name: s_at(p, &["name"]).unwrap_or_default(),
        office: "Environment and Climate Change Canada".to_string(),
        issued: s_at(p, &["forecastGroup", "timestamp"])
            .map(|ts| crate::provider::to_local_rfc3339(&ts, ProviderId::Eccc, lat, lon))
            .unwrap_or_default(),
        headline: texts.first().cloned().unwrap_or_default(),
        synoptic: texts.join("\n\n"),
        warn_short: String::new(),
        warn_medium: String::new(),
        forecasts,
    }))
}

// ---- alerts ----

fn fetch_alert_features(lat: f64, lon: f64) -> ApiResult<Vec<Value>> {
    let body = crate::provider::cached_get_bytes(
        &format!("{BASE}/collections/weather-alerts/items"),
        &[
            ("bbox", format!("{},{},{},{}", lon - 2.0, lat - 2.0, lon + 2.0, lat + 2.0)),
            ("f", "json".to_string()),
            ("lang", "en".to_string()),
            ("limit", "50".to_string()),
        ],
        BODY_LIMIT,
        std::time::Duration::from_secs(60),
    )?;
    let resp: Value = serde_json::from_slice(&body)
        .map_err(|e| format!("parse failed: {e}"))?;
    Ok(resp.get("features").and_then(|f| f.as_array()).cloned().unwrap_or_default())
}

fn alert_severity(props: &Value) -> &'static str {
    match props.get("risk_colour_en").and_then(|v| v.as_str()).unwrap_or("").to_ascii_lowercase().as_str() {
        "red" => "severe",
        "orange" => "moderate",
        "yellow" => "minor",
        _ => match props.get("alert_type").and_then(|v| v.as_str()).unwrap_or("") {
            "warning" => "severe",
            "watch" => "moderate",
            _ => "minor",
        },
    }
}

fn alert_from_feature(f: &Value, lat: f64, lon: f64) -> Option<crate::api::Alert> {
    let p = props(f);
    let get_str = |k: &str| p.get(k).and_then(|v| v.as_str()).map(|s| s.to_string());
    let fid = get_str("feature_id").unwrap_or_default();
    Some(crate::api::Alert {
        id: crate::provider::fnv1a_id(&fid),
        severity: Some(alert_severity(p).to_string()),
        onset: get_str("publication_datetime")
            .map(|ts| crate::provider::to_local_rfc3339(&ts, ProviderId::Eccc, lat, lon))
            .unwrap_or_default(),
        expires: get_str("expiration_datetime")
            .map(|ts| crate::provider::to_local_rfc3339(&ts, ProviderId::Eccc, lat, lon)),
        event_de: None,
        event_en: get_str("alert_name_en"),
        headline_de: None,
        headline_en: get_str("alert_short_name_en").or_else(|| get_str("alert_name_en")),
        description_de: None,
        description_en: get_str("alert_text_en"),
        instruction_de: None,
        instruction_en: None,
        source: crate::api::AlertSource::Dwd,
        is_civil: Some(false),
        alert_source_label: Some("ECCC".to_string()),
        external_id: Some(fid),
        area_desc: get_str("feature_name_en"),
        sender_name: Some("Environment Canada".to_string()),
        is_cancel: false,
    })
}

pub fn alerts(lat: f64, lon: f64) -> ApiResult<crate::api::AlertsResponse> {
    let features = fetch_alert_features(lat, lon)?;
    let mut out = Vec::new();
    for f in &features {
        let polys = crate::warning_map::geojson_polygons(f);
        if !polys.is_empty() && !crate::warning_map::point_in_polys(lat, lon, &polys) {
            continue;
        }
        out.extend(alert_from_feature(f, lat, lon));
    }
    Ok(crate::api::AlertsResponse {
        alerts: out,
        location: None,
        civil_failed: false,
    })
}

pub fn warning_map(lat: f64, lon: f64) -> ApiResult<WarningMap> {
    let features = fetch_alert_features(lat, lon)?;
    let mut areas = Vec::new();
    for f in &features {
        let polys = crate::warning_map::geojson_polygons(f);
        if polys.is_empty() {
            continue;
        }
        let p = props(f);
        let get_str = |k: &str| p.get(k).and_then(|v| v.as_str()).map(|s| s.to_string());
        let severity = alert_severity(p);
        let (r, g, b) = crate::alerts::severity_color(Some(severity));
        areas.push(WarningArea {
            event: get_str("alert_name_en").unwrap_or_default(),
            severity: severity.to_string(),
            color: (r, g, b),
            headline: get_str("alert_short_name_en").unwrap_or_default(),
            description: get_str("alert_text_en").unwrap_or_default(),
            instruction: None,
            expires: get_str("expiration_datetime")
                .map(|ts| crate::provider::to_local_rfc3339(&ts, ProviderId::Eccc, lat, lon)),
            polygons: polys,
        });
    }
    areas.sort_by_key(|a| crate::alerts::severity_rank(Some(&a.severity)));
    Ok(WarningMap { areas })
}

// ---- climate-daily history ----

pub fn history_day(lat: f64, lon: f64, date: &str) -> ApiResult<Option<WeatherResponse>> {
    let resp: Value = get_json_url_limited(
        &format!("{BASE}/collections/climate-daily/items"),
        &[
            ("bbox", format!("{},{},{},{}", lon - 0.5, lat - 0.5, lon + 0.5, lat + 0.5)),
            ("datetime", format!("{date}T00:00:00Z")),
            ("f", "json".to_string()),
            ("limit", "100".to_string()),
        ],
        BODY_LIMIT,
    )?;
    let features = resp.get("features").and_then(|f| f.as_array()).cloned().unwrap_or_default();
    // Group by station (geometry point), pick nearest with a mean temp.
    let mut best: Option<(f64, Value)> = None;
    for f in &features {
        let p = props(f);
        let mean = p.get("MEAN_TEMPERATURE").and_then(|v| v.as_f64());
        if mean.is_none() {
            continue;
        }
        let Some(coords) = f.get("geometry").and_then(|g| g.get("coordinates")).and_then(|c| c.as_array()) else {
            continue;
        };
        let (slon, slat) = (coords.first().and_then(|v| v.as_f64()).unwrap_or(lon),
                             coords.get(1).and_then(|v| v.as_f64()).unwrap_or(lat));
        let d = distance_km(lat, lon, slat, slon);
        if best.as_ref().is_none_or(|(bd, _)| d < *bd) {
            best = Some((d, f.clone()));
        }
    }
    let Some((_, feature)) = best else { return Ok(None) };
    let p = props(&feature);
    let num = |k: &str| p.get(k).and_then(|v| v.as_f64());
    let off = crate::provider::local_date_offset(ProviderId::Eccc, lat, lon, date);
    let rec = |hour: u32, temp: Option<f64>, precip: Option<f64>| WeatherRecord {
        timestamp: crate::provider::local_stamp(date, hour, off),
        temperature: temp,
        precipitation: precip.or(Some(0.0)),
        precipitation_probability: None,
        relative_humidity: None,
        condition: None,
        icon: None,
        solar: None,
        sunshine: None,
        wind_speed: None,
        wind_direction: None,
        wind_gust_speed: None,
    };
    Ok(Some(WeatherResponse {
        weather: vec![
            rec(3, num("MIN_TEMPERATURE"), None),
            rec(12, num("MEAN_TEMPERATURE"), None),
            rec(15, num("MAX_TEMPERATURE"), num("TOTAL_PRECIPITATION")),
        ],
        fallback: false,
    }))
}

// ---- GeoMet-WMS radar (past composite + extrapolation) ----

fn wms_url(layer: &str, bbox: (f64, f64, f64, f64), time: DateTime<Utc>) -> String {
    format!(
        "https://geo.weather.gc.ca/geomet?SERVICE=WMS&VERSION=1.3.0&REQUEST=GetMap&LAYERS={layer}&FORMAT=image/png&TRANSPARENT=true&CRS=EPSG:3857&BBOX={},{},{},{}&WIDTH=512&HEIGHT=512&TIME={}",
        bbox.0, bbox.1, bbox.2, bbox.3,
        time.format("%Y-%m-%dT%H:%M:%SZ")
    )
}

pub fn radar_frames(lat: f64, lon: f64, coverage: &str) -> ApiResult<RadarFrames> {
    let radius = crate::settings::radar_radius_m(coverage) as f64;
    let (min_x, min_y, max_x, max_y, north, south, west, east) =
        crate::provider::wms_mercator_box(lat, lon, radius);
    let bbox = (min_x, min_y, max_x, max_y);
    let now = Utc::now();
    let floor6 = now - Duration::minutes(now.minute() as i64 % 6) - Duration::seconds(now.second() as i64);
    let mut jobs: Vec<(DateTime<Utc>, &'static str, bool)> = Vec::new();
    for i in (0..20).rev() {
        jobs.push((floor6 - Duration::minutes(6 * i), "RADAR_1KM_RRAI", false));
    }
    for i in 1..=10 {
        jobs.push((floor6 + Duration::minutes(6 * i), "Radar_1km_RainPrecipRate-Extrapolation", true));
    }
    let frames: Vec<(String, RadarFrameData)> = std::thread::scope(|scope| {
        jobs.iter().map(|(t, layer, _)| {
            let url = wms_url(layer, bbox, *t);
            scope.spawn(move || {
                let bytes = crate::provider::cached_get_bytes(
                    &url, &[], 4 * 1024 * 1024, std::time::Duration::from_secs(300),
                ).ok()?;
                Some((crate::provider::to_local_rfc3339(
                    &t.to_rfc3339(), ProviderId::Eccc, lat, lon,
                ), RadarFrameData::Png {
                    bytes, north, south, west, east,
                }))
            })
        }).collect::<Vec<_>>()
        .into_iter()
        .map(|h| h.join().unwrap_or(None))
        .flatten()
        .collect()
    });
    if frames.is_empty() {
        return Err("ECCC radar unavailable".into());
    }
    Ok(RadarFrames { frames, has_forecast: true })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_citypage_fixture() {
        let v: Value = serde_json::from_str(include_str!("../../../../tests/fixtures/eccc_citypage.json")).unwrap();
        let feature = v.get("features").and_then(|f| f.as_array()).unwrap().first().unwrap();
        let current = current_from_feature(feature, 43.65, -79.38);
        assert!(current.weather.temperature.is_some());
        assert!(current.weather.icon.is_some());
        assert!(current.sources.first().and_then(|s| s.station_name.as_ref()).is_some());
        assert!(
            current.weather.timestamp.ends_with("-05:00") || current.weather.timestamp.ends_with("-04:00"),
            "{}", current.weather.timestamp
        );
        let records = weather_from_feature(feature, 43.65, -79.38);
        assert!(records.len() > 24, "records={}", records.len());
        assert!(records.iter().any(|r| r.temperature.is_some()));
        assert!(
            records.iter().all(|r| r.timestamp.ends_with("-05:00") || r.timestamp.ends_with("-04:00")),
            "{}", records[0].timestamp
        );
    }

    #[test]
    fn nearest_site_prefers_observed_sites() {
        let site = |lon: f64, lat: f64, temp: Option<f64>| serde_json::json!({
            "geometry": { "type": "Point", "coordinates": [lon, lat] },
            "properties": { "currentConditions": {
                "temperature": { "value": { "en": temp } },
            } },
        });
        let near_without = site(-79.39, 43.65, None);
        let near_with_temp = site(-79.38, 43.66, Some(11.5));
        let far_with_temp = site(-79.6, 43.8, Some(8.5));

        // A site with an observation beats a slightly nearer one without.
        let pick = nearest_feature(&[near_without.clone(), far_with_temp.clone()], 43.653, -79.384).unwrap();
        assert_eq!(pick, far_with_temp);
        let pick = nearest_feature(&[near_without.clone(), far_with_temp, near_with_temp.clone()], 43.653, -79.384).unwrap();
        assert_eq!(pick, near_with_temp);
        // With no observed site at all the nearest one is still used.
        assert_eq!(nearest_feature(&[near_without.clone()], 43.653, -79.384).unwrap(), near_without);
        assert!(nearest_feature(&[], 43.653, -79.384).is_none());
    }

    #[test]
    fn evening_forecast_starting_with_tonight_keeps_all_days() {
        let mut v: Value = serde_json::from_str(include_str!("../../../../tests/fixtures/eccc_citypage.json")).unwrap();
        let feature = &mut v["features"][0];
        let forecasts = feature["properties"]["forecastGroup"]["forecasts"].as_array_mut().unwrap();
        // Evening issuance: no "Today" pair, the array starts with "Tonight".
        forecasts.remove(0);
        let records = weather_from_feature(feature, 43.65, -79.38);
        let days = crate::daily::aggregate(&records);
        let monday = days.iter().find(|d| d.date.to_string() == "2026-12-14").expect("Monday rows");
        assert!(monday.tmax.is_some(), "{monday:?}");
        assert!(monday.tmin.is_some(), "{monday:?}");
    }

    #[test]
    fn parses_alerts_fixture() {
        let v: Value = serde_json::from_str(include_str!("../../../../tests/fixtures/eccc_alerts.json")).unwrap();
        let features = v.get("features").and_then(|f| f.as_array()).unwrap();
        assert!(!features.is_empty());
        let polys = crate::warning_map::geojson_polygons(&features[0]);
        assert!(!polys.is_empty());
        assert_eq!(alert_severity(props(&features[0])), "minor");
        let alert = alert_from_feature(&features[0], 43.65, -79.38).unwrap();
        assert_eq!(alert.alert_source_label.as_deref(), Some("ECCC"));
        assert!(alert.onset.ends_with("-05:00"), "{}", alert.onset);
    }

    #[test]
    fn uv_days_use_local_dates() {
        let v: Value = serde_json::from_str(include_str!("../../../../tests/fixtures/eccc_citypage.json")).unwrap();
        let report = uv_from_feature(&v["features"][0], 43.65, -79.38).expect("UV report");
        // First hourly step is 14:00Z = 09:00 in Toronto, so the local date
        // must not be taken from the UTC slice.
        assert_eq!(report.forecast_day, "2026-12-13");
        assert_eq!(report.today, 1);
    }

    #[test]
    fn icon_keywords() {
        assert_eq!(icon_from_text("Chance of showers", true).0, "rain");
        assert_eq!(icon_from_text("Mainly sunny", false).1, "partly-cloudy-night");
        assert_eq!(icon_from_text("Blowing snow", true).0, "snow");
    }
}
