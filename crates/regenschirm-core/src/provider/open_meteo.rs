//! Open-Meteo client: the global fallback for every location without a
//! dedicated national provider. Canonical Regenschirm values throughout
//! (km/h wind, °C, hPa, mm, %).

use crate::api::{
    ApiResult, CurrentResponse, CurrentWeather, WeatherRecord, WeatherResponse,
    get_json_url_limited,
};
use chrono::{DateTime, FixedOffset, NaiveDateTime};
use serde::Deserialize;

const FORECAST_URL: &str = "https://api.open-meteo.com/v1/forecast";
const ARCHIVE_URL: &str = "https://archive-api.open-meteo.com/v1/archive";
const BODY_LIMIT: u64 = 10 * 1024 * 1024;

/// WMO weather code -> canonical (condition, icon). Icons use the day
/// variant at night too when no distinct night icon exists below.
pub fn wmo_to_condition_icon(code: i64, is_day: bool) -> (&'static str, &'static str) {
    let day = is_day;
    match code {
        0 => ("dry", if day { "clear-day" } else { "clear-night" }),
        1 | 2 => ("dry", if day { "partly-cloudy-day" } else { "partly-cloudy-night" }),
        3 => ("dry", "cloudy"),
        45 | 48 => ("fog", "fog"),
        51 | 53 | 55 | 56 | 57 => ("rain", "rain"),
        61 | 63 | 65 | 66 | 67 | 80 | 81 | 82 => ("rain", "rain"),
        71 | 73 | 75 | 77 | 85 | 86 => ("snow", "snow"),
        95 | 96 | 99 => ("thunderstorm", "thunderstorm"),
        _ => ("dry", "cloudy"),
    }
}

#[derive(Debug, Deserialize)]
struct ForecastResponse {
    #[serde(default)]
    utc_offset_seconds: i64,
    #[serde(default)]
    current: Option<FcCurrent>,
    #[serde(default)]
    hourly: Option<FcHourly>,
}

#[derive(Debug, Deserialize)]
struct FcCurrent {
    #[serde(default)]
    time: Option<String>,
    #[serde(default)]
    temperature_2m: Option<f64>,
    #[serde(default)]
    relative_humidity_2m: Option<f64>,
    #[serde(default)]
    dew_point_2m: Option<f64>,
    #[serde(default)]
    weather_code: Option<i64>,
    #[serde(default)]
    cloud_cover: Option<f64>,
    #[serde(default)]
    pressure_msl: Option<f64>,
    #[serde(default)]
    wind_speed_10m: Option<f64>,
    #[serde(default)]
    wind_direction_10m: Option<f64>,
    #[serde(default)]
    wind_gusts_10m: Option<f64>,
    #[serde(default)]
    precipitation: Option<f64>,
    #[serde(default)]
    is_day: Option<i64>,
    #[serde(default)]
    shortwave_radiation: Option<f64>,
}

#[derive(Debug, Default, Deserialize)]
struct FcHourly {
    #[serde(default)]
    time: Vec<String>,
    #[serde(default)]
    temperature_2m: Vec<Option<f64>>,
    #[serde(default)]
    relative_humidity_2m: Vec<Option<f64>>,
    #[serde(default)]
    precipitation: Vec<Option<f64>>,
    #[serde(default)]
    precipitation_probability: Vec<Option<f64>>,
    #[serde(default)]
    weather_code: Vec<Option<i64>>,
    #[serde(default)]
    wind_speed_10m: Vec<Option<f64>>,
    #[serde(default)]
    wind_direction_10m: Vec<Option<f64>>,
    #[serde(default)]
    wind_gusts_10m: Vec<Option<f64>>,
    #[serde(default)]
    shortwave_radiation: Vec<Option<f64>>,
    #[serde(default)]
    sunshine_duration: Vec<Option<f64>>,
    #[serde(default)]
    is_day: Vec<Option<i64>>,
}

pub(crate) fn stamp(naive: &str, offset_secs: i64) -> String {
    // Open-Meteo (timezone=auto) returns "YYYY-MM-DDTHH:MM" local wall
    // times plus utc_offset_seconds; rebuild a parseable RFC 3339 stamp.
    let Some(offset) = FixedOffset::east_opt(offset_secs as i32) else {
        return naive.to_string();
    };
    let Some(dt) = NaiveDateTime::parse_from_str(naive, "%Y-%m-%dT%H:%M").ok()
        .or_else(|| NaiveDateTime::parse_from_str(naive, "%Y-%m-%dT%H:%M:%S").ok())
    else {
        return naive.to_string();
    };
    dt.and_local_timezone(offset)
        .single()
        .map(|d: DateTime<FixedOffset>| d.to_rfc3339())
        .unwrap_or_else(|| naive.to_string())
}

fn hourly_records(resp: &ForecastResponse) -> Vec<WeatherRecord> {
    let Some(h) = &resp.hourly else { return Vec::new() };
    let get = |v: &[Option<f64>], i: usize| v.get(i).copied().flatten();
    h.time.iter().enumerate().map(|(i, t)| {
        let code = h.weather_code.get(i).copied().flatten().unwrap_or(3);
        let is_day = h.is_day.get(i).copied().flatten().unwrap_or(1) == 1;
        let (condition, icon) = wmo_to_condition_icon(code, is_day);
        WeatherRecord {
            timestamp: stamp(t, resp.utc_offset_seconds),
            temperature: get(&h.temperature_2m, i),
            precipitation: get(&h.precipitation, i),
            precipitation_probability: get(&h.precipitation_probability, i),
            relative_humidity: get(&h.relative_humidity_2m, i),
            condition: Some(condition.to_string()),
            icon: Some(icon.to_string()),
            solar: get(&h.shortwave_radiation, i).map(|w| w / 1000.0),
            sunshine: get(&h.sunshine_duration, i).map(|s| s / 60.0),
            wind_speed: get(&h.wind_speed_10m, i),
            wind_direction: get(&h.wind_direction_10m, i),
            wind_gust_speed: get(&h.wind_gusts_10m, i),
        }
    }).collect()
}

fn forecast_params(lat: f64, lon: f64) -> Vec<(&'static str, String)> {
    forecast_params_for(lat, lon, None, 10)
}

fn forecast_params_for(lat: f64, lon: f64, model: Option<&str>, days: u8) -> Vec<(&'static str, String)> {
    let mut params = vec![
        ("latitude", lat.to_string()),
        ("longitude", lon.to_string()),
        ("hourly", "temperature_2m,relative_humidity_2m,precipitation,precipitation_probability,weather_code,wind_speed_10m,wind_direction_10m,wind_gusts_10m,shortwave_radiation,sunshine_duration,is_day".to_string()),
        ("forecast_days", days.to_string()),
        ("timezone", "auto".to_string()),
    ];
    if let Some(model) = model {
        params.push(("models", model.to_string()));
    }
    params
}

pub fn current_weather(lat: f64, lon: f64) -> ApiResult<CurrentResponse> {
    let params = vec![
        ("latitude", lat.to_string()),
        ("longitude", lon.to_string()),
        ("current", "temperature_2m,relative_humidity_2m,dew_point_2m,weather_code,cloud_cover,pressure_msl,wind_speed_10m,wind_direction_10m,wind_gusts_10m,precipitation,is_day,shortwave_radiation".to_string()),
        ("timezone", "auto".to_string()),
    ];
    let resp: ForecastResponse = get_json_url_limited(FORECAST_URL, &params, BODY_LIMIT)?;
    let c = resp.current.unwrap_or(FcCurrent {
        time: None, temperature_2m: None, relative_humidity_2m: None,
        dew_point_2m: None, weather_code: None, cloud_cover: None,
        pressure_msl: None, wind_speed_10m: None, wind_direction_10m: None,
        wind_gusts_10m: None, precipitation: None, is_day: None,
        shortwave_radiation: None,
    });
    let is_day = c.is_day.unwrap_or(1) == 1;
    let (condition, icon) = wmo_to_condition_icon(c.weather_code.unwrap_or(3), is_day);
    let ts = c.time.as_deref().map(|t| stamp(t, resp.utc_offset_seconds))
        .unwrap_or_else(|| chrono::Utc::now().to_rfc3339());
    Ok(CurrentResponse {
        weather: CurrentWeather {
            timestamp: ts,
            source_id: None,
            icon: Some(icon.to_string()),
            condition: Some(condition.to_string()),
            temperature: c.temperature_2m,
            dew_point: c.dew_point_2m,
            relative_humidity: c.relative_humidity_2m,
            pressure_msl: c.pressure_msl,
            visibility: None,
            cloud_cover: c.cloud_cover,
            precipitation_60: c.precipitation,
            sunshine_60: None,
            solar_60: c.shortwave_radiation.map(|w| w / 1000.0),
            wind_speed_10: c.wind_speed_10m,
            wind_direction_10: c.wind_direction_10m,
            wind_gust_speed_10: c.wind_gusts_10m,
        },
        sources: Vec::new(),
        fallback: false,
    })
}

pub fn weather(lat: f64, lon: f64) -> ApiResult<WeatherResponse> {
    let resp: ForecastResponse = get_json_url_limited(FORECAST_URL, &forecast_params(lat, lon), BODY_LIMIT)?;
    Ok(WeatherResponse { weather: hourly_records(&resp), fallback: false, days4_10_open_meteo: false, daily: Vec::new(), hourly_open_meteo: false, confidence: Vec::new(), confidence_open_meteo: false, })
}

/// Hourly forecast from one specific Open-Meteo model (e.g. MeteoSwiss
/// ICON-CH1 for Switzerland). Marks the response as Open-Meteo-sourced.
pub fn weather_with_model(lat: f64, lon: f64, model: &str, days: u8) -> ApiResult<WeatherResponse> {
    let resp: ForecastResponse = get_json_url_limited(
        FORECAST_URL, &forecast_params_for(lat, lon, Some(model), days), BODY_LIMIT,
    )?;
    Ok(WeatherResponse {
        weather: hourly_records(&resp), fallback: false, days4_10_open_meteo: false,
        daily: Vec::new(), hourly_open_meteo: true, confidence: Vec::new(), confidence_open_meteo: false,
    })
}

/// One calendar day (YYYY-MM-DD) from the ERA5 archive.
pub fn history_day(lat: f64, lon: f64, date: &str) -> ApiResult<Option<WeatherResponse>> {
    let params = vec![
        ("latitude", lat.to_string()),
        ("longitude", lon.to_string()),
        ("start_date", date.to_string()),
        ("end_date", date.to_string()),
        ("hourly", "temperature_2m,precipitation,weather_code,wind_speed_10m,wind_direction_10m,wind_gusts_10m,sunshine_duration,is_day".to_string()),
        ("timezone", "auto".to_string()),
    ];
    let resp: ForecastResponse = get_json_url_limited(ARCHIVE_URL, &params, BODY_LIMIT)?;
    let records = hourly_records(&resp);
    Ok(Some(WeatherResponse { weather: records, fallback: false, days4_10_open_meteo: false, daily: Vec::new(), hourly_open_meteo: false, confidence: Vec::new(), confidence_open_meteo: false, }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wmo_mapping_is_canonical() {
        assert_eq!(wmo_to_condition_icon(0, true), ("dry", "clear-day"));
        assert_eq!(wmo_to_condition_icon(0, false), ("dry", "clear-night"));
        assert_eq!(wmo_to_condition_icon(2, true), ("dry", "partly-cloudy-day"));
        assert_eq!(wmo_to_condition_icon(3, true), ("dry", "cloudy"));
        assert_eq!(wmo_to_condition_icon(48, true), ("fog", "fog"));
        assert_eq!(wmo_to_condition_icon(65, true), ("rain", "rain"));
        assert_eq!(wmo_to_condition_icon(75, true), ("snow", "snow"));
        assert_eq!(wmo_to_condition_icon(96, true), ("thunderstorm", "thunderstorm"));
        assert_eq!(wmo_to_condition_icon(999, true), ("dry", "cloudy"));
    }

    #[test]
    fn parses_forecast_fixture() {
        let r: ForecastResponse = serde_json::from_str(include_str!("../../../../tests/fixtures/open_meteo_forecast.json")).unwrap();
        let recs = hourly_records(&r);
        assert_eq!(recs.len(), 3);
        assert!(recs[0].timestamp.contains('T'));
        assert!(recs.iter().any(|w| w.temperature.is_some()));
        assert!(recs.iter().all(|w| w.icon.as_deref().is_some_and(|i| !i.is_empty())));
        // sunshine_duration is seconds in Open-Meteo -> minutes here.
        if let Some(s) = recs.iter().find_map(|w| w.sunshine) {
            assert!(s < 24.0 * 60.0, "sunshine {s} looks like seconds");
        }
    }

    #[test]
    fn stamp_attaches_offset() {
        let s = stamp("2026-06-21T14:00", 7200);
        assert!(s.starts_with("2026-06-21T14:00:00"), "{s}");
        assert!(crate::api::parse_ts(&s).is_some(), "{s}");
    }
}
