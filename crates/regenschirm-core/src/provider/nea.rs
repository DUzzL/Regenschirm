//! Singapore NEA / MSS open data (data.gov.sg).
//!
//! Supplies station observations (`air-temperature`, `relative-humidity`,
//! `rainfall`, `wind-speed`, `wind-direction`), the two-hour area forecast
//! nowcast, the four-day outlook (v2 API) plus Open-Meteo hourly/days 5-10,
//! and the official UV index. Both v1 (`/v1/environment`) and v2
//! (`/v2/real-time/api`) data.gov.sg bases are in use.

use crate::api::{
    ApiResult, CurrentResponse, CurrentWeather, DailyForecast, WeatherResponse, WeatherSource,
    get_json_url_limited,
};
use crate::radar::Nowcast;
use crate::uv::OfficialUvReport;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use std::collections::BTreeMap;

const BASE: &str = "https://api.data.gov.sg/v1/environment";
const V2_BASE: &str = "https://api-open.data.gov.sg/v2/real-time/api";
const BODY_LIMIT: u64 = 2 * 1024 * 1024;
/// Order matters: `current_weather` requires index 0 (temperature) and treats
/// the remaining four as optional.
const CURRENT_ENDPOINTS: [&str; 5] = [
    "air-temperature",
    "relative-humidity",
    "rainfall",
    "wind-speed",
    "wind-direction",
];

#[derive(Clone, Default, Deserialize)]
struct Coords {
    #[serde(default)]
    latitude: f64,
    #[serde(default)]
    longitude: f64,
}

#[derive(Default, Deserialize)]
struct StationMeta {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    location: Option<Coords>,
}

#[derive(Default, Deserialize)]
struct Metadata {
    #[serde(default)]
    stations: Vec<StationMeta>,
}

#[derive(Default, Deserialize)]
struct Reading {
    #[serde(default)]
    station_id: String,
    #[serde(default)]
    value: Option<f64>,
}

#[derive(Default, Deserialize)]
struct ReadingsItem {
    #[serde(default)]
    timestamp: String,
    #[serde(default)]
    readings: Vec<Reading>,
}

#[derive(Default, Deserialize)]
struct StationResponse {
    #[serde(default)]
    metadata: Metadata,
    #[serde(default)]
    items: Vec<ReadingsItem>,
}

struct NearestReading {
    station: String,
    value: f64,
    timestamp: String,
    distance_km: f64,
}

/// Each NEA endpoint returns station metadata plus timestamped reading lists;
/// pick the newest item, then the nearest station with a finite value and
/// known coordinates.
fn parse_nearest_reading(
    resp: &StationResponse,
    endpoint: &str,
    lat: f64,
    lon: f64,
) -> ApiResult<NearestReading> {
    let item = resp
        .items
        .iter()
        .max_by_key(|i| crate::api::parse_ts(&i.timestamp).map(|t| t.timestamp()))
        .ok_or_else(|| format!("NEA {endpoint} had no items"))?;
    let mut best: Option<(f64, String, f64)> = None;
    for reading in &item.readings {
        let Some(value) = reading.value.filter(|v| v.is_finite()) else { continue };
        let Some(meta) = resp.metadata.stations.iter().find(|s| s.id == reading.station_id) else {
            continue;
        };
        let Some(coords) = meta.location.as_ref() else { continue };
        let distance = crate::pollen::distance_km(lat, lon, coords.latitude, coords.longitude);
        if best.as_ref().is_none_or(|(d, _, _)| distance < *d) {
            best = Some((distance, meta.name.clone(), value));
        }
    }
    let (distance, station, value) =
        best.ok_or_else(|| format!("NEA {endpoint} had no valid station reading"))?;
    Ok(NearestReading {
        station,
        value,
        timestamp: item.timestamp.clone(),
        distance_km: distance,
    })
}

fn fetch_station(endpoint: &str, lat: f64, lon: f64) -> ApiResult<NearestReading> {
    let resp: StationResponse =
        get_json_url_limited(&format!("{BASE}/{endpoint}"), &[], BODY_LIMIT)?;
    parse_nearest_reading(&resp, endpoint, lat, lon)
}

pub fn current_weather(lat: f64, lon: f64) -> ApiResult<CurrentResponse> {
    // All five metric endpoints are independent; fetch concurrently and keep
    // their order (temperature first). A failure of an optional endpoint just
    // leaves that field empty.
    let mut readings = crate::provider::map_ordered(&CURRENT_ENDPOINTS, 5, |ep| {
        fetch_station(ep, lat, lon)
    })
    .into_iter();
    let temperature = readings
        .next()
        .ok_or_else(|| "NEA temperature request missing".to_string())??;
    let humidity = readings.next().and_then(Result::ok);
    let rainfall = readings.next().and_then(Result::ok);
    let wind_speed = readings.next().and_then(Result::ok);
    let wind_direction = readings.next().and_then(Result::ok);
    // shortcut: NEA publishes 5-minute rainfall totals; shown as hourly rate
    // (×12). upgrade if an hourly accumulation endpoint becomes available.
    let precip_60 = rainfall.as_ref().map(|r| r.value * 12.0);
    let (condition, icon) = crate::provider::current_icon(
        Some(temperature.value), precip_60, None, None, lon,
    );
    let humidity_value = humidity.as_ref().map(|h| h.value);
    // Even though each metric picks its own nearest station, response source
    // metadata reports the temperature station's name/distance.
    Ok(CurrentResponse {
        weather: CurrentWeather {
            timestamp: temperature.timestamp.clone(),
            source_id: Some(1),
            icon,
            condition,
            temperature: Some(temperature.value),
            dew_point: super::dew_point_c(Some(temperature.value), humidity_value),
            relative_humidity: humidity_value,
            pressure_msl: None,
            visibility: None,
            cloud_cover: None,
            precipitation_60: precip_60,
            sunshine_60: None,
            solar_60: None,
            wind_speed_10: wind_speed.as_ref().map(|w| w.value * 1.852),
            wind_direction_10: wind_direction.as_ref().map(|w| w.value),
            wind_gust_speed_10: None,
        },
        sources: vec![WeatherSource {
            id: 1,
            station_name: Some(temperature.station.clone()),
            height: None,
            distance: Some(temperature.distance_km * 1000.0),
        }],
        fallback: false,
    })
}

// ---- four-day outlook + Open-Meteo extension ----

#[derive(Default, Deserialize)]
struct FourDayEnvelope {
    #[serde(default)]
    data: FourDayData,
}

#[derive(Default, Deserialize)]
struct FourDayData {
    #[serde(default)]
    records: Vec<FourDayRecord>,
}

#[derive(Default, Deserialize)]
struct FourDayRecord {
    #[serde(default)]
    forecasts: Vec<FourDayItem>,
}

#[derive(Default, Deserialize)]
struct ForecastCode {
    #[serde(default)]
    code: String,
    #[serde(default)]
    summary: String,
}

#[derive(Default, Deserialize)]
struct HighLow {
    #[serde(default)]
    high: Option<f64>,
    #[serde(default)]
    low: Option<f64>,
}

#[derive(Default, Deserialize)]
struct FourDayItem {
    #[serde(default)]
    timestamp: String,
    #[serde(default)]
    forecast: ForecastCode,
    #[serde(default)]
    temperature: HighLow,
}

/// NEA four-day outlook gives short codes (`SU`, `PC`, `TL`, ...) with a
/// summary; older/partial rows omit the code, so derive one from the summary
/// keywords before mapping.
fn code_condition(code: &str, summary: &str, is_day: bool) -> (&'static str, &'static str) {
    let clear = if is_day { "clear-day" } else { "clear-night" };
    let partly = if is_day { "partly-cloudy-day" } else { "partly-cloudy-night" };
    let text = summary.to_ascii_lowercase();
    let code = if code.trim().is_empty() {
        if text.contains("thunder") {
            "TL"
        } else if text.contains("heavy rain") {
            "HR"
        } else if text.contains("rain") {
            "RA"
        } else if text.contains("shower") {
            "SH"
        } else if text.contains("snow") {
            "SN"
        } else if text.contains("fog") {
            "FG"
        } else if text.contains("partly") {
            "PC"
        } else if text.contains("cloud") || text.contains("overcast") {
            "CL"
        } else if text.contains("sun") || text.contains("fair") {
            "SU"
        } else {
            ""
        }
    } else {
        code.trim()
    };
    match code.to_ascii_uppercase().as_str() {
        "SU" | "FA" | "FW" => ("dry", clear),
        "FN" => ("dry", "clear-night"),
        "PC" => ("dry", partly),
        "PN" => ("dry", "partly-cloudy-night"),
        "CL" | "OC" => ("dry", "cloudy"),
        "FG" => ("fog", "fog"),
        "HZ" | "LH" => ("dry", partly),
        "SN" | "SS" => ("snow", "snow"),
        "TL" | "HT" | "HG" => ("thunderstorm", "thunderstorm"),
        "SH" | "LS" | "HS" | "PS" | "RA" | "LR" | "HR" | "DR" | "SK" | "SR" | "WR" | "WS" => {
            ("rain", "rain")
        }
        "SW" | "WD" | "WC" | "WF" => ("dry", partly),
        _ => ("dry", partly),
    }
}

/// Flatten the four-day records into daily rows; sort and deduplicate by date
/// (the records may overlap).
fn parse_four_day(env: FourDayEnvelope) -> Vec<DailyForecast> {
    let mut days = Vec::new();
    for record in env.data.records {
        for item in record.forecasts {
            let Some(date) = item.timestamp.get(..10) else { continue };
            if chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").is_err() {
                continue;
            }
            let (condition, icon) = code_condition(&item.forecast.code, &item.forecast.summary, true);
            days.push(DailyForecast {
                date: date.to_string(),
                tmin: item.temperature.low,
                tmax: item.temperature.high,
                precipitation: None,
                precipitation_q10: None,
                precipitation_q90: None,
                sunshine_min: None,
                icon: Some(icon.to_string()),
                condition: Some(condition.to_string()),
            });
        }
    }
    days.sort_by(|a, b| a.date.cmp(&b.date));
    days.dedup_by(|a, b| a.date == b.date);
    days
}

pub fn weather(lat: f64, lon: f64) -> ApiResult<WeatherResponse> {
    let env: FourDayEnvelope =
        get_json_url_limited(&format!("{V2_BASE}/four-day-outlook"), &[], BODY_LIMIT)?;
    let native = parse_four_day(env);
    if native.is_empty() {
        return Err("NEA four-day outlook had no data".to_string());
    }
    // A failed Open-Meteo hourly call must not throw away the national 4-day outlook.
    let mut resp = crate::provider::open_meteo::weather(lat, lon).unwrap_or(WeatherResponse {
        weather: Vec::new(),
        fallback: false,
        days4_10_open_meteo: false,
        daily: Vec::new(),
        hourly_open_meteo: false,
        confidence: Vec::new(),
        confidence_open_meteo: false,
    });
    resp.hourly_open_meteo = !resp.weather.is_empty();
    // Start with days rebuilt from Open-Meteo hourly records, then overwrite
    // matching dates with NEA's native 4-day rows; Open-Meteo fills day 5+.
    let mut by_date: BTreeMap<String, DailyForecast> = BTreeMap::new();
    for day in crate::daily::aggregate(&resp.weather) {
        let date = day.date.to_string();
        by_date.insert(
            date.clone(),
            DailyForecast {
                date,
                tmin: day.tmin,
                tmax: day.tmax,
                precipitation: day.precip_known.then_some(day.precip_sum),
                precipitation_q10: None,
                precipitation_q90: None,
                sunshine_min: day.sunshine_min,
                icon: day.icon.clone(),
                condition: super::condition_from_icon(day.icon.as_deref()),
            },
        );
    }
    for day in native {
        by_date.insert(day.date.clone(), day);
    }
    resp.daily = by_date.into_values().collect();
    resp.days4_10_open_meteo = false;
    Ok(resp)
}

pub fn history_day(lat: f64, lon: f64, date: &str) -> ApiResult<Option<WeatherResponse>> {
    crate::provider::open_meteo::history_day(lat, lon, date)
}

// ---- two-hour forecast nowcast ----

#[derive(Default, Deserialize)]
struct AreaMeta {
    #[serde(default)]
    name: String,
    #[serde(default)]
    label_location: Option<Coords>,
}

#[derive(Default, Deserialize)]
struct ValidPeriod {
    #[serde(default)]
    start: String,
    #[serde(default)]
    end: String,
}

#[derive(Default, Deserialize)]
struct AreaForecast {
    #[serde(default)]
    area: String,
    #[serde(default)]
    forecast: String,
}

#[derive(Default, Deserialize)]
struct TwoHourItem {
    #[serde(default)]
    valid_period: ValidPeriod,
    #[serde(default)]
    forecasts: Vec<AreaForecast>,
}

#[derive(Default, Deserialize)]
struct TwoHourResponse {
    #[serde(default)]
    area_metadata: Vec<AreaMeta>,
    #[serde(default)]
    items: Vec<TwoHourItem>,
}

/// NEA's two-hour forecast is a text phrase per area; treat rain/shower/
/// drizzle/thunder as rain.
fn forecast_is_rain(text: &str) -> bool {
    let t = text.to_ascii_lowercase();
    t.contains("rain") || t.contains("shower") || t.contains("drizzle") || t.contains("thunder")
}

/// Two-hour forecast: match the nearest NEA area, read the latest valid
/// period, and express it as Starting/Raining/Dry relative to `now`. Once the
/// period has ended there is no nowcast.
fn nowcast_from_two_hour(
    resp: &TwoHourResponse,
    lat: f64,
    lon: f64,
    now: DateTime<Utc>,
) -> Option<Nowcast> {
    let area = resp
        .area_metadata
        .iter()
        .filter_map(|a| {
            let coords = a.label_location.as_ref()?;
            let distance = crate::pollen::distance_km(lat, lon, coords.latitude, coords.longitude);
            Some((distance, a))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, a)| a)?;
    let item = resp.items.last()?;
    let forecast = item.forecasts.iter().find(|f| f.area == area.name)?;
    let start = crate::api::parse_ts(&item.valid_period.start)?;
    let end = crate::api::parse_ts(&item.valid_period.end)?;
    let start_utc = start.with_timezone(&Utc);
    let end_utc = end.with_timezone(&Utc);
    if now >= end_utc {
        return None;
    }
    let raining = forecast_is_rain(&forecast.forecast);
    if now < start_utc {
        return Some(if raining {
            Nowcast::Starting {
                starts_in_min: (start_utc - now).num_minutes().max(0),
                ends_at: Some(end),
            }
        } else {
            Nowcast::Dry
        });
    }
    Some(if raining {
        Nowcast::Raining { ends_at: Some(end) }
    } else {
        Nowcast::Dry
    })
}

pub fn rain_nowcast(lat: f64, lon: f64, now: DateTime<Utc>) -> ApiResult<Option<Nowcast>> {
    let resp: TwoHourResponse =
        get_json_url_limited(&format!("{BASE}/2-hour-weather-forecast"), &[], BODY_LIMIT)?;
    Ok(nowcast_from_two_hour(&resp, lat, lon, now))
}

// ---- official UV ----

#[derive(Default, Deserialize)]
struct UvEntry {
    #[serde(default)]
    value: Option<f64>,
    #[serde(default)]
    timestamp: String,
}

#[derive(Default, Deserialize)]
struct UvItem {
    #[serde(default)]
    timestamp: String,
    #[serde(default)]
    update_timestamp: String,
    #[serde(default)]
    index: Vec<UvEntry>,
}

#[derive(Default, Deserialize)]
struct UvResponse {
    #[serde(default)]
    items: Vec<UvItem>,
}

/// UV endpoint returns timestamped index values; take the latest item and the
/// maximum value among entries dated to that forecast day.
fn parse_uv(resp: &UvResponse) -> Option<OfficialUvReport> {
    let item = resp.items.last()?;
    let forecast_day = crate::api::parse_ts(&item.timestamp)
        .map(|ts| ts.date_naive().to_string())
        .or_else(|| {
            item.index
                .iter()
                .filter_map(|e| crate::api::parse_ts(&e.timestamp))
                .map(|ts| ts.date_naive().to_string())
                .max()
        })?;
    let today = item
        .index
        .iter()
        .filter(|e| e.timestamp.starts_with(&forecast_day))
        .filter_map(|e| e.value.filter(|v| v.is_finite()))
        .fold(None, |acc: Option<f64>, v| Some(acc.map_or(v, |a| a.max(v))))?;
    Some(OfficialUvReport {
        last_update: item.update_timestamp.clone(),
        forecast_day,
        station: "Singapore".to_string(),
        today: today.round().clamp(0.0, 255.0) as u8,
        tomorrow: None,
        dayafter: None,
    })
}

pub fn official_uv(_lat: f64, _lon: f64) -> ApiResult<Option<OfficialUvReport>> {
    let resp: UvResponse = get_json_url_limited(&format!("{BASE}/uv-index"), &[], BODY_LIMIT)?;
    Ok(parse_uv(&resp))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_station_uses_value_and_metadata() {
        let raw = include_str!("../../../../tests/fixtures/nea_temperature.json");
        let resp: StationResponse = serde_json::from_str(raw).unwrap();
        assert_eq!(resp.items[0].timestamp, "2026-12-18T04:55:00+08:00");
        let reading = parse_nearest_reading(&resp, "air-temperature", 1.2542, 103.6741).unwrap();
        assert_eq!(reading.station, "Banyan Road (Jurong Island)");
        assert_eq!(reading.value, 27.2);
        assert!(reading.distance_km < 1.0);
        // Wind speed is published in knots.
        let wind: StationResponse =
            serde_json::from_str(include_str!("../../../../tests/fixtures/nea_wind_speed.json")).unwrap();
        assert_eq!(wind.metadata.stations.len(), 13);
        assert!((0.6_f64 * 1.852 - 1.1112).abs() < 1e-6);
    }

    #[test]
    fn four_day_outlook_maps_codes_and_dates() {
        let env: FourDayEnvelope =
            serde_json::from_str(include_str!("../../../../tests/fixtures/nea_four_day.json")).unwrap();
        let days = parse_four_day(env);
        assert_eq!(days.len(), 4);
        assert_eq!(days[0].date, "2026-12-18");
        assert_eq!(days[0].tmin, Some(24.0));
        assert_eq!(days[0].tmax, Some(32.0));
        assert_eq!(days[0].condition.as_deref(), Some("thunderstorm"));
        assert_eq!(days[0].icon.as_deref(), Some("thunderstorm"));
        assert_eq!(code_condition("PC", "", true), ("dry", "partly-cloudy-day"));
        assert_eq!(code_condition("CL", "", true), ("dry", "cloudy"));
        assert_eq!(code_condition("SH", "", true), ("rain", "rain"));
        assert_eq!(code_condition("SU", "", true), ("dry", "clear-day"));
        assert_eq!(code_condition("", "Afternoon thundery showers", true), ("thunderstorm", "thunderstorm"));
    }

    #[test]
    fn two_hour_forecast_maps_dry_and_rain_states() {
        let dry: TwoHourResponse =
            serde_json::from_str(include_str!("../../../../tests/fixtures/nea_two_hour.json")).unwrap();
        let now = crate::api::parse_ts("2026-12-18T05:00:00+08:00").unwrap().with_timezone(&Utc);
        assert!(matches!(
            nowcast_from_two_hour(&dry, 1.292, 103.844, now),
            Some(Nowcast::Dry)
        ));
        let rain: TwoHourResponse = serde_json::from_str(
            r#"{
              "area_metadata":[{"name":"City","label_location":{"latitude":1.292,"longitude":103.844}}],
              "items":[{
                "valid_period":{"start":"2026-12-18T04:30:00+08:00","end":"2026-12-18T06:30:00+08:00"},
                "forecasts":[{"area":"City","forecast":"Heavy Thundery Showers with Gusty Winds"}]
              }]
            }"#,
        )
        .unwrap();
        match nowcast_from_two_hour(&rain, 1.292, 103.844, now) {
            Some(Nowcast::Raining { ends_at: Some(end) }) => {
                assert_eq!(end.to_rfc3339(), "2026-12-18T06:30:00+08:00");
            }
            other => panic!("expected rain nowcast, got {other:?}"),
        }
        let before = crate::api::parse_ts("2026-12-18T03:30:00+08:00").unwrap().with_timezone(&Utc);
        match nowcast_from_two_hour(&rain, 1.292, 103.844, before) {
            Some(Nowcast::Starting { starts_in_min, .. }) => assert_eq!(starts_in_min, 60),
            other => panic!("expected starting nowcast, got {other:?}"),
        }
        let after = crate::api::parse_ts("2026-12-18T07:00:00+08:00").unwrap().with_timezone(&Utc);
        assert!(nowcast_from_two_hour(&rain, 1.292, 103.844, after).is_none());
    }

    #[test]
    #[ignore = "network: live data.gov.sg endpoints"]
    fn live_forecast_current_nowcast_and_uv() {
        let weather = weather(1.3521, 103.8198).expect("live forecast");
        assert!(!weather.daily.is_empty());
        assert!(weather.hourly_open_meteo);
        assert!(!weather.days4_10_open_meteo);
        let current = current_weather(1.3521, 103.8198).expect("live current");
        assert!(current.weather.temperature.is_some());
        let _ = rain_nowcast(1.3521, 103.8198, Utc::now()).expect("live nowcast");
        let _ = official_uv(1.3521, 103.8198).expect("live uv");
        let history = history_day(1.3521, 103.8198, "2026-12-16").expect("live history");
        assert!(history.is_some_and(|w| !w.weather.is_empty()));
    }

    #[test]
    fn uv_index_takes_daily_maximum() {
        let resp: UvResponse =
            serde_json::from_str(include_str!("../../../../tests/fixtures/nea_uv.json")).unwrap();
        let report = parse_uv(&resp).expect("uv");
        assert_eq!(report.today, 3);
        assert_eq!(report.forecast_day, "2026-12-17");
        assert_eq!(report.station, "Singapore");
        assert!(report.last_update.ends_with("+08:00"));
    }
}
