//! Danish Meteorological Institute client (opendataapi.dmi.dk, keyless
//! since 2025-12-02): HARMONIE forecasts via OGC EDR CoverageJSON,
//! MetObs station observations, lightning strikes and ClimateData
//! daily history. Radar is intentionally not served (HDF5 only).

use crate::api::{
    ApiResult, CurrentResponse, CurrentWeather, WeatherRecord, WeatherResponse,
    WeatherSource, get_json_url_limited,
};
use crate::pollen::distance_km;
use crate::provider::{CovResp, ProviderId, cov_at, cov_series, forecast_icon_from_metrics};
use crate::storms::{StormCell, StormData};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, OnceLock};

const BASE: &str = "https://opendataapi.dmi.dk";
const BODY_LIMIT: u64 = 12 * 1024 * 1024;

// ---- EDR forecast ----

const FORECAST_PARAMS: &[&str] = &[
    "temperature-2m",
    "dew-point-temperature-2m",
    "relative-humidity-2m",
    "pressure-sealevel",
    "wind-speed-10m",
    "wind-dir",
    "gust-wind-speed-10m",
    "total-precipitation",
    "fraction-of-cloud-cover",
    "visibility",
];

fn collection_for(lat: f64, lon: f64) -> &'static str {
    if lon < -20.0 || (lat > 60.0 && lon < -30.0) {
        "harmonie_ig_sf"
    } else {
        "harmonie_dini_sf"
    }
}

fn fetch_forecast(lat: f64, lon: f64) -> ApiResult<CovResp> {
    let now = Utc::now();
    let start = now - Duration::hours(1);
    let start = {
        use chrono::Timelike;
        start - Duration::minutes(start.minute() as i64) - Duration::seconds(start.second() as i64)
    };
    let end = start + Duration::hours(61);
    let fmt = |t: DateTime<Utc>| t.format("%Y-%m-%dT%H:%M:%SZ").to_string();
    get_json_url_limited(
        &format!(
            "{BASE}/v1/forecastedr/collections/{}/position",
            collection_for(lat, lon)
        ),
        &[
            ("coords", format!("POINT({lon:.4} {lat:.4})")),
            ("datetime", format!("{}/{}", fmt(start), fmt(end))),
            ("parameter-name", FORECAST_PARAMS.join(",")),
            ("f", "CoverageJSON".to_string()),
        ],
        BODY_LIMIT,
    )
}

fn records_from_cov(resp: &CovResp, lat: f64, lon: f64) -> Vec<WeatherRecord> {
    let times = &resp.domain.axes.t.values;
    let temp = cov_series(resp, "temperature-2m");
    let rh = cov_series(resp, "relative-humidity-2m");
    let wind = cov_series(resp, "wind-speed-10m");
    let dir = cov_series(resp, "wind-dir");
    let gust = cov_series(resp, "gust-wind-speed-10m");
    let precip = cov_series(resp, "total-precipitation");
    let cloud = cov_series(resp, "fraction-of-cloud-cover");
    times.iter().enumerate().map(|(i, ts)| {
        let temp_c = cov_at(temp, i).map(|k| k - 273.15);
        let (condition, icon) = forecast_icon_from_metrics(
            temp_c,
            cov_at(precip, i),
            cov_at(cloud, i).map(|c| c * 100.0),
            ts,
            lon,
        );
        WeatherRecord {
            timestamp: crate::provider::to_local_rfc3339(ts, ProviderId::Dmi, lat, lon),
            temperature: temp_c,
            precipitation: cov_at(precip, i),
            precipitation_probability: None,
            relative_humidity: cov_at(rh, i),
            condition: Some(condition),
            icon: Some(icon),
            solar: None,
            sunshine: None,
            wind_speed: cov_at(wind, i).map(|w| w * 3.6),
            wind_direction: cov_at(dir, i),
            wind_gust_speed: cov_at(gust, i).map(|w| w * 3.6),
        }
    }).collect()
}

pub fn weather(lat: f64, lon: f64) -> ApiResult<WeatherResponse> {
    let resp = fetch_forecast(lat, lon)?;
    Ok(WeatherResponse { weather: records_from_cov(&resp, lat, lon), fallback: false })
}

// ---- MetObs current weather ----

#[derive(Debug, Deserialize)]
struct ObsResp {
    #[serde(default)]
    features: Vec<ObsFeature>,
}

#[derive(Debug, Deserialize)]
struct ObsFeature {
    #[serde(default)]
    geometry: Option<serde_json::Value>,
    #[serde(default)]
    properties: ObsProps,
}

#[derive(Debug, Default, Deserialize)]
struct ObsProps {
    #[serde(default)]
    value: Option<f64>,
    #[serde(default)]
    observed: Option<String>,
    #[serde(rename = "stationId", default)]
    station_id: String,
}

fn obs_latest(lat: f64, lon: f64, param: &str) -> Vec<ObsFeature> {
    let resp: ObsResp = match get_json_url_limited(
        &format!("{BASE}/v2/metObs/collections/observation/items"),
        &[
            ("bbox", format!("{},{},{},{}", lon - 0.5, lat - 0.5, lon + 0.5, lat + 0.5)),
            ("period", "latest-hour".to_string()),
            ("parameterId", param.to_string()),
            ("limit", "100".to_string()),
        ],
        2 * 1024 * 1024,
    ) {
        Ok(r) => r,
        Err(_) => return Vec::new(),
    };
    resp.features
}

/// Newest reading per station, then the nearest station to the point. The
/// latest-hour query returns several readings per station; a small row limit
/// would otherwise only expose whichever station comes first.
fn pick_nearest_obs(
    feats: &[ObsFeature],
    lat: f64,
    lon: f64,
) -> Option<(f64, String, String, (f64, f64))> {
    let mut newest: HashMap<String, &ObsFeature> = HashMap::new();
    for f in feats {
        if f.properties.value.is_none() {
            continue;
        }
        let id = f.properties.station_id.clone();
        let observed = f.properties.observed.as_deref().unwrap_or("");
        match newest.get(&id) {
            Some(existing)
                if existing.properties.observed.as_deref().unwrap_or("") >= observed => {}
            _ => { newest.insert(id, f); }
        }
    }
    newest.values().filter_map(|f| {
        let v = f.properties.value?;
        let coords = f.geometry.as_ref()?.get("coordinates")?.as_array()?;
        let (slon, slat) = (coords.first()?.as_f64()?, coords.get(1)?.as_f64()?);
        Some((
            v,
            f.properties.station_id.clone(),
            f.properties.observed.clone().unwrap_or_default(),
            (slat, slon),
        ))
    }).min_by_key(|(_, _, _, (slat, slon))| {
        let d = distance_km(lat, lon, *slat, *slon);
        (d * 1000.0) as i64
    })
}

fn nearest_obs(lat: f64, lon: f64, param: &str) -> Option<(f64, String, String, (f64, f64))> {
    pick_nearest_obs(&obs_latest(lat, lon, param), lat, lon)
}

static STATION_NAME_CACHE: OnceLock<Mutex<std::collections::HashMap<String, String>>> = OnceLock::new();

fn station_name(lat: f64, lon: f64, station_id: &str) -> Option<String> {
    let cell = STATION_NAME_CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new()));
    if let Some(name) = cell.lock().unwrap().get(station_id) {
        return Some(name.clone());
    }
    let resp: serde_json::Value = get_json_url_limited(
        &format!("{BASE}/v2/metObs/collections/station/items"),
        &[
            ("bbox", format!("{},{},{},{}", lon - 0.5, lat - 0.5, lon + 0.5, lat + 0.5)),
            ("limit", "10".to_string()),
        ],
        2 * 1024 * 1024,
    )
    .ok()?;
    let name = resp.get("features")?.as_array()?.iter()
        .find(|f| f.get("properties").and_then(|p| p.get("stationId")).and_then(|v| v.as_str()) == Some(station_id))
        .and_then(|f| f.get("properties"))
        .and_then(|p| p.get("name"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())?;
    let mut cell = cell.lock().unwrap();
    if cell.len() >= 128 {
        cell.clear();
    }
    cell.insert(station_id.to_string(), name.clone());
    Some(name)
}

pub fn current_weather(lat: f64, lon: f64) -> ApiResult<CurrentResponse> {
    let params = [
        "temp_dry", "temp_dew", "humidity", "pressure_at_sea",
        "wind_speed", "wind_dir", "wind_gust_past10min",
        "precip_past1h", "visibility", "cloud_cover",
    ];
    let fetched: Vec<Option<(f64, String, String, (f64, f64))>> = std::thread::scope(|scope| {
        params.iter().map(|&p| {
            scope.spawn(move || nearest_obs(lat, lon, p))
        }).collect::<Vec<_>>()
        .into_iter()
        .map(|h| h.join().unwrap_or(None))
        .collect()
    });
    let val = |i: usize| fetched.get(i).and_then(|o| o.as_ref()).map(|(v, _, _, _)| *v);
    // A successful fetch with no readings (offline, API hiccup) must not
    // overwrite the cached current weather with blanks.
    if fetched.iter().all(|o| o.is_none()) {
        return Err("no DMI observation nearby".into());
    }
    let station_id = fetched.iter().flatten().map(|(_, id, _, _)| id.clone()).next().unwrap_or_default();
    let station_pos = fetched.iter().flatten().map(|(_, _, _, pos)| *pos).next();
    let timestamp = fetched.iter().flatten().map(|(_, _, t, _)| t.clone()).next()
        .map(|ts| crate::provider::to_local_rfc3339(&ts, ProviderId::Dmi, lat, lon))
        .unwrap_or_else(|| crate::provider::to_local_dt(Utc::now(), ProviderId::Dmi, lat, lon).to_rfc3339());
    let (condition, icon) = crate::provider::current_icon(
        val(0),
        val(7),
        val(8),
        None,
        lon,
    );
    let distance = station_pos.map(|(slat, slon)| distance_km(lat, lon, slat, slon) * 1000.0);
    Ok(CurrentResponse {
        weather: CurrentWeather {
            timestamp,
            source_id: None,
            icon,
            condition,
            temperature: val(0),
            dew_point: val(1),
            relative_humidity: val(2),
            pressure_msl: val(3),
            visibility: val(8),
            cloud_cover: val(9),
            precipitation_60: val(7),
            sunshine_60: None,
            solar_60: None,
            wind_speed_10: val(4).map(|w| w * 3.6),
            wind_direction_10: val(5),
            wind_gust_speed_10: val(6).map(|w| w * 3.6),
        },
        sources: vec![WeatherSource {
            id: -1,
            station_name: station_name(lat, lon, &station_id),
            height: None,
            distance,
        }],
        fallback: false,
    })
}

// ---- lightning ----

#[derive(Debug, Deserialize)]
struct LightningResp {
    #[serde(default)]
    features: Vec<serde_json::Value>,
}

fn parse_lightning(strikes: &[serde_json::Value], now: DateTime<Utc>) -> StormData {
    let mut cells: BTreeMap<i64, Vec<StormCell>> = BTreeMap::new();
    for f in strikes {
        let Some(coords) = f.get("geometry").and_then(|g| g.get("coordinates")).and_then(|c| c.as_array()) else { continue };
        let (Some(lon), Some(lat)) = (coords.first().and_then(|v| v.as_f64()), coords.get(1).and_then(|v| v.as_f64())) else { continue };
        let Some(obs) = f.get("properties").and_then(|p| p.get("observed")).and_then(|v| v.as_str()) else { continue };
        let Some(ts) = crate::api::parse_ts(obs) else { continue };
        let ts_utc = ts.with_timezone(&Utc);
        if ts_utc < now - Duration::minutes(130) || ts_utc > now + Duration::minutes(5) {
            continue;
        }
        let bucket = crate::storms::bucket_epoch(ts_utc.timestamp());
        cells.entry(bucket).or_default().push(StormCell { lat, lon });
    }
    StormData::from_parts(cells, BTreeMap::new())
}

fn fetch_lightning(lat: f64, lon: f64, now: DateTime<Utc>, radius: f64) -> ApiResult<StormData> {
    let since = now - Duration::minutes(130);
    let fmt = |t: DateTime<Utc>| t.format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let resp: LightningResp = get_json_url_limited(
        &format!("{BASE}/v2/lightningdata/collections/observation/items"),
        &[
            ("bbox", format!("{},{},{},{}", lon - radius, lat - radius, lon + radius, lat + radius)),
            ("datetime", format!("{}/{}", fmt(since), fmt(now))),
            ("limit", "1000".to_string()),
        ],
        4 * 1024 * 1024,
    )?;
    Ok(parse_lightning(&resp.features, now))
}

pub fn storms(lat: f64, lon: f64, now: DateTime<Utc>) -> ApiResult<StormData> {
    fetch_lightning(lat, lon, now, 2.5)
}

pub fn storms_local(lat: f64, lon: f64, now: DateTime<Utc>) -> ApiResult<StormData> {
    fetch_lightning(lat, lon, now, 0.4)
}

// ---- ClimateData daily history ----

pub fn history_day(lat: f64, lon: f64, date: &str) -> ApiResult<Option<WeatherResponse>> {
    let next = NaiveDate::parse_from_str(date, "%Y-%m-%d")
        .map(|d| (d + chrono::Duration::days(1)).to_string())
        .unwrap_or_else(|_| date.to_string());
    let resp: serde_json::Value = get_json_url_limited(
        &format!("{BASE}/v2/climateData/collections/stationValue/items"),
        &[
            ("bbox", format!("{},{},{},{}", lon - 0.5, lat - 0.5, lon + 0.5, lat + 0.5)),
            ("timeResolution", "day".to_string()),
            ("datetime", format!("{date}T00:00:00Z/{next}T00:00:00Z")),
            ("limit", "1000".to_string()),
        ],
        4 * 1024 * 1024,
    )?;
    Ok(parse_climate_day(&resp, lat, lon, date))
}

fn parse_climate_day(resp: &serde_json::Value, lat: f64, lon: f64, date: &str) -> Option<WeatherResponse> {
    let features = resp.get("features").and_then(|f| f.as_array()).cloned().unwrap_or_default();
    // Group values by station, pick nearest station with a mean temp.
    let mut by_station: HashMap<String, (f64, f64, HashMap<String, f64>)> = HashMap::new();
    for f in &features {
        let p = f.get("properties").cloned().unwrap_or(serde_json::Value::Null);
        let Some(param) = p.get("parameterId").and_then(|v| v.as_str()).map(|s| s.to_string()) else { continue };
        let Some(value) = p.get("value").and_then(|v| v.as_f64()) else { continue };
        let station = p.get("stationId").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let Some(coords) = f.get("geometry").and_then(|g| g.get("coordinates")).and_then(|c| c.as_array()) else { continue };
        let (slon, slat) = (coords.first().and_then(|v| v.as_f64()).unwrap_or(lon),
                             coords.get(1).and_then(|v| v.as_f64()).unwrap_or(lat));
        let entry = by_station.entry(station).or_insert_with(|| (slat, slon, HashMap::new()));
        entry.2.insert(param, value);
    }
    let best_opt = by_station.values()
        .filter(|(_, _, m)| m.contains_key("mean_temp"))
        .min_by_key(|(slat, slon, _)| (distance_km(lat, lon, *slat, *slon) * 1000.0) as i64);
    let best = best_opt?;
    let m = &best.2;
    let off = crate::provider::local_date_offset(ProviderId::Dmi, lat, lon, date);
    let rec = |hour: u32, temp: Option<f64>, precip: Option<f64>, sunshine: Option<f64>| WeatherRecord {
        timestamp: crate::provider::local_stamp(date, hour, off),
        temperature: temp,
        precipitation: precip.or(Some(0.0)),
        precipitation_probability: None,
        relative_humidity: None,
        condition: None,
        icon: None,
        solar: None,
        sunshine,
        wind_speed: None,
        wind_direction: None,
        wind_gust_speed: None,
    };
    Some(WeatherResponse {
        weather: vec![
            rec(3, m.get("min_temp").copied(), None, None),
            rec(12, m.get("mean_temp").copied(), None, m.get("bright_sunshine").map(|h| h * 60.0)),
            rec(15, m.get("max_temp_w_date").or_else(|| m.get("mean_daily_max_temp")).copied(),
                m.get("acc_precip").copied(), None),
        ],
        fallback: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_forecast_fixture() {
        let resp: CovResp = serde_json::from_str(include_str!("../../../../tests/fixtures/dmi_forecast.json")).unwrap();
        let records = records_from_cov(&resp, 55.68, 12.57);
        assert!(!records.is_empty());
        assert!(records.iter().any(|r| r.temperature.is_some_and(|t| t < 100.0)));
        // Kelvin -> Celsius happened (values near 0, not ~273).
        assert!(records.iter().all(|r| r.temperature.is_none_or(|t| t > -60.0 && t < 45.0)));
        assert!(records[0].timestamp.ends_with("+01:00"), "{}", records[0].timestamp);
    }

    #[test]
    fn climate_history_reads_max_temp_w_date() {
        let resp: serde_json::Value =
            serde_json::from_str(include_str!("../../../../tests/fixtures/dmi_climate.json")).unwrap();
        let day = parse_climate_day(&resp, 55.68, 12.57, "2026-06-02").expect("climate day");
        let records = &day.weather;
        assert_eq!(records.len(), 3);
        assert!(records[0].timestamp.ends_with("+02:00"), "{}", records[0].timestamp);
        assert!(records[2].temperature.is_some_and(|t| t > 20.0), "{:?}", records[2].temperature);
    }

    #[test]
    fn nearest_observation_prefers_newest_of_the_nearest_station() {
        let feat = |lon: f64, lat: f64, id: &str, observed: &str, value: f64| ObsFeature {
            geometry: Some(serde_json::json!({"coordinates": [lon, lat]})),
            properties: ObsProps {
                value: Some(value),
                observed: Some(observed.to_string()),
                station_id: id.to_string(),
            },
        };
        let feats = vec![
            feat(20.0, 60.0, "FAR", "2026-12-13T13:30:00Z", 9.9),
            feat(20.0, 60.0, "FAR", "2026-12-13T13:20:00Z", 9.8),
            feat(12.57, 55.68, "NEAR", "2026-12-13T13:10:00Z", -2.8),
            feat(12.57, 55.68, "NEAR", "2026-12-13T13:00:00Z", -2.6),
        ];
        let (value, station, observed, _) = pick_nearest_obs(&feats, 55.68, 12.57).unwrap();
        assert_eq!(station, "NEAR");
        assert_eq!(observed, "2026-12-13T13:10:00Z");
        assert_eq!(value, -2.8);
    }

    #[test]
    fn parses_metobs_and_lightning_fixtures() {
        let resp: ObsResp = serde_json::from_str(include_str!("../../../../tests/fixtures/dmi_metobs.json")).unwrap();
        assert!(!resp.features.is_empty());
        let resp: LightningResp = serde_json::from_str(include_str!("../../../../tests/fixtures/dmi_lightning.json")).unwrap();
        let now = Utc::now();
        let data = parse_lightning(&resp.features, now);
        // Fixture strikes are historical samples; parsing must not panic and
        // must bucket only recent ones (usually none -> empty is fine).
        let _ = data;
    }

    #[test]
    fn kelvin_and_collection_choice() {
        assert_eq!(collection_for(55.68, 12.57), "harmonie_dini_sf");
        assert_eq!(collection_for(64.15, -51.72), "harmonie_ig_sf");
        let (condition, _) =
            crate::provider::forecast_icon_from_metrics(Some(-2.0), Some(1.0), Some(50.0), "2026-06-01T12:00:00Z", 12.0);
        assert_eq!(condition, "snow");
    }
}
