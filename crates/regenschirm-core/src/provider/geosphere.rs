//! GeoSphere Austria client (ZAMG): TAWES stations, AROME NWP, INCA
//! nowcast, ZAMG warnings (EPSG:31287 polygons) and SPARTACUS history.
//! All endpoints keyless, CC BY 4.0.

use crate::api::{
    ApiResult, CurrentResponse, CurrentWeather, WeatherRecord, WeatherResponse,
    WeatherSource, get_json_url_limited,
};
use crate::pollen::distance_km;
use crate::provider::ProviderId;
use crate::radar::{Nowcast, nowcast_from_samples};
use crate::warning_map::{WarningArea, WarningMap, WarningPoly};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::{OnceLock, Mutex};
use std::time::{Duration, Instant};

const HUB: &str = "https://dataset.api.hub.geosphere.at/v1";
const BODY_LIMIT: u64 = 10 * 1024 * 1024;

// ---- shared timeseries-GeoJSON shape ----

#[derive(Debug, Deserialize)]
struct TsResp {
    #[serde(default)]
    timestamps: Vec<String>,
    #[serde(default)]
    features: Vec<TsFeature>,
}

#[derive(Debug, Deserialize)]
struct TsFeature {
    #[serde(default)]
    properties: TsProps,
}

#[derive(Debug, Default, Deserialize)]
struct TsProps {
    #[serde(default)]
    parameters: HashMap<String, TsParam>,
}

#[derive(Debug, Deserialize)]
struct TsParam {
    #[serde(default)]
    data: Vec<Option<f64>>,
}

fn param<'a>(resp: &'a TsResp, name: &str) -> &'a [Option<f64>] {
    resp.features
        .first()
        .and_then(|f| f.properties.parameters.get(name))
        .map(|p| p.data.as_slice())
        .unwrap_or(&[])
}

fn at(data: &[Option<f64>], i: usize) -> Option<f64> {
    data.get(i).copied().flatten()
}

fn wind_from_uv(u: Option<f64>, v: Option<f64>) -> (Option<f64>, Option<f64>) {
    match (u, v) {
        (Some(u), Some(v)) => {
            let speed = (u * u + v * v).sqrt() * 3.6;
            let dir = ((-u).atan2(-v)).to_degrees().rem_euclid(360.0);
            (Some(speed), Some(dir))
        }
        _ => (None, None),
    }
}

/// Rain/snow/cloud icon derivation from amounts (the `sy` symbol codes are
/// undocumented; amounts + cloud cover + radiation are stable).
fn derive_icon(precip: Option<f64>, snow: Option<f64>, cape: Option<f64>, cloud: Option<f64>, day: bool) -> (&'static str, &'static str) {
    let p = precip.unwrap_or(0.0);
    let s = snow.unwrap_or(0.0);
    if p > 0.0 && cape.unwrap_or(0.0) > 250.0 {
        return ("thunderstorm", "thunderstorm");
    }
    if p > 0.0 {
        if s >= 0.5 * p && s > 0.0 {
            return ("snow", "snow");
        }
        if s > 0.0 {
            return ("sleet", "sleet");
        }
        return ("rain", "rain");
    }
    match cloud.unwrap_or(50.0) {
        c if c >= 90.0 => ("dry", "cloudy"),
        c if c >= 40.0 => ("dry", if day { "partly-cloudy-day" } else { "partly-cloudy-night" }),
        _ => ("dry", if day { "clear-day" } else { "clear-night" }),
    }
}

// ---- forecast (AROME NWP, 61 h hourly) ----

const NWP_PARAMS: &str = "2t,rain,sf,tp,10u,10v,10fg,2r,tcc,msl,ssrd,sund,cape";

fn parse_nwp(body: &str, lat: f64, lon: f64) -> ApiResult<Vec<WeatherRecord>> {
    let resp: TsResp = serde_json::from_str(body).map_err(|e| format!("parse failed: {e}"))?;
    Ok(records_from_nwp(&resp, lat, lon))
}

fn records_from_nwp(resp: &TsResp, lat: f64, lon: f64) -> Vec<WeatherRecord> {
    let temp = param(resp, "2t");
    let rain = param(resp, "rain");
    let snow = param(resp, "sf");
    let tp = param(resp, "tp");
    let u = param(resp, "10u");
    let v = param(resp, "10v");
    let gust = param(resp, "10fg");
    let rh = param(resp, "2r");
    let cloud = param(resp, "tcc");
    let ssrd = param(resp, "ssrd");
    let sund = param(resp, "sund");
    let cape = param(resp, "cape");
    resp.timestamps.iter().enumerate().map(|(i, ts)| {
        let precip = at(tp, i).or_else(|| match (at(rain, i), at(snow, i)) {
            (Some(r), Some(s)) => Some(r + s),
            (Some(r), None) => Some(r),
            (None, Some(s)) => Some(s),
            _ => None,
        });
        let (wind_speed, wind_dir) = wind_from_uv(at(u, i), at(v, i));
        let day = at(ssrd, i).unwrap_or(0.0) > 0.0 || at(sund, i).unwrap_or(0.0) > 0.0;
        let (condition, icon) = derive_icon(precip, at(snow, i), at(cape, i), at(cloud, i), day);
        WeatherRecord {
            timestamp: crate::provider::to_local_rfc3339(ts, ProviderId::GeoSphere, lat, lon),
            temperature: at(temp, i),
            precipitation: precip,
            precipitation_probability: None,
            relative_humidity: at(rh, i),
            condition: Some(condition.to_string()),
            icon: Some(icon.to_string()),
            solar: at(ssrd, i).map(|w| w / 1000.0),
            sunshine: at(sund, i).map(|s| s / 60.0),
            wind_speed,
            wind_direction: wind_dir,
            wind_gust_speed: at(gust, i).map(|g| g * 3.6),
        }
    }).collect()
}

pub fn weather(lat: f64, lon: f64) -> ApiResult<WeatherResponse> {
    let body = crate::api::get_bytes_url(
        &format!("{HUB}/timeseries/forecast/nwp-v2-1h-1km"),
        &[
            ("lat_lon", format!("{lat},{lon}")),
            ("parameters", NWP_PARAMS.to_string()),
            ("output_format", "geojson".to_string()),
        ],
        BODY_LIMIT,
    )?;
    let text = String::from_utf8_lossy(&body).into_owned();
    Ok(WeatherResponse { weather: parse_nwp(&text, lat, lon)?, fallback: false })
}

// ---- current weather from the nearest TAWES station ----

#[derive(Debug, Clone)]
struct TawesStation {
    id: String,
    name: String,
    lat: f64,
    lon: f64,
    height: Option<f64>,
}

#[derive(Debug, Deserialize)]
struct TawesMeta {
    #[serde(default)]
    stations: Vec<TawesStationRaw>,
}

#[derive(Debug, Deserialize)]
struct TawesStationRaw {
    id: serde_json::Value,
    #[serde(default)]
    name: String,
    #[serde(default)]
    lat: f64,
    #[serde(default)]
    lon: f64,
    #[serde(default)]
    altitude: Option<f64>,
    #[serde(default)]
    is_active: Option<bool>,
}

static STATION_CACHE: OnceLock<Mutex<Option<(Instant, Vec<TawesStation>)>>> = OnceLock::new();

fn tawes_stations() -> ApiResult<Vec<TawesStation>> {
    let cell = STATION_CACHE.get_or_init(|| Mutex::new(None));
    if let Some((at, stations)) = cell.lock().unwrap().as_ref() {
        if at.elapsed() < Duration::from_secs(24 * 3600) {
            return Ok(stations.clone());
        }
    }
    let meta: TawesMeta = get_json_url_limited(
        &format!("{HUB}/station/current/tawes-v1-10min/metadata"),
        &[],
        BODY_LIMIT,
    )?;
    let stations: Vec<TawesStation> = meta.stations.into_iter()
        .filter(|s| s.is_active.unwrap_or(true) && s.lat != 0.0)
        .map(|s| TawesStation {
            id: match &s.id {
                serde_json::Value::String(v) => v.clone(),
                serde_json::Value::Number(v) => v.to_string(),
                _ => String::new(),
            },
            name: s.name,
            lat: s.lat,
            lon: s.lon,
            height: s.altitude,
        })
        .filter(|s| !s.id.is_empty())
        .collect();
    if stations.is_empty() {
        return Err("TAWES station list is empty".into());
    }
    *cell.lock().unwrap() = Some((Instant::now(), stations.clone()));
    Ok(stations)
}

fn title_case(s: &str) -> String {
    s.to_lowercase()
        .split_whitespace()
        .map(|w| {
            let mut c = w.chars();
            match c.next() {
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
fn parse_tawes(body: &str) -> ApiResult<TsResp> {
    serde_json::from_str(body).map_err(|e| format!("parse failed: {e}"))
}

pub fn current_weather(lat: f64, lon: f64) -> ApiResult<CurrentResponse> {
    let stations = tawes_stations()?;
    let station = stations.iter()
        .map(|s| (distance_km(lat, lon, s.lat, s.lon), s))
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, s)| s.clone())
        .ok_or("no TAWES station")?;
    let resp: TsResp = get_json_url_limited(
        &format!("{HUB}/station/current/tawes-v1-10min"),
        &[
            ("station_ids", station.id.clone()),
            ("parameters", "TL,FF,FFX,DD,RR,PRED,RF,SO".to_string()),
            ("output_format", "geojson".to_string()),
        ],
        BODY_LIMIT,
    )?;
    let temp = at(param(&resp, "TL"), 0);
    let rh = at(param(&resp, "RF"), 0);
    let dew_point = match (temp, rh) {
        (Some(t), Some(r)) if r > 0.0 => {
            // Magnus formula.
            let a = (r / 100.0).ln() + 17.27 * t / (237.7 + t);
            Some(237.7 * a / (17.27 - a))
        }
        _ => None,
    };
    let dist_m = distance_km(lat, lon, station.lat, station.lon) * 1000.0;
    let precip = at(param(&resp, "RR"), 0);
    let (condition, icon) = crate::provider::current_icon(
        temp,
        precip.map(|r| r * 6.0),
        None,
        at(param(&resp, "SO"), 0).map(|s| s > 0.0),
        lon,
    );
    let timestamp = resp.timestamps.first()
        .map(|ts| crate::provider::to_local_rfc3339(ts, ProviderId::GeoSphere, lat, lon))
        .unwrap_or_else(|| {
            crate::provider::to_local_dt(Utc::now(), ProviderId::GeoSphere, lat, lon).to_rfc3339()
        });
    Ok(CurrentResponse {
        weather: CurrentWeather {
            timestamp,
            source_id: None,
            icon,
            condition,
            temperature: temp,
            dew_point,
            relative_humidity: rh,
            pressure_msl: at(param(&resp, "PRED"), 0),
            visibility: None,
            cloud_cover: None,
            precipitation_60: precip.map(|r| r * 6.0),
            sunshine_60: None,
            solar_60: None,
            wind_speed_10: at(param(&resp, "FF"), 0).map(|w| w * 3.6),
            wind_direction_10: at(param(&resp, "DD"), 0),
            wind_gust_speed_10: at(param(&resp, "FFX"), 0).map(|w| w * 3.6),
        },
        sources: vec![WeatherSource {
            id: -1,
            station_name: Some(title_case(&station.name)),
            height: station.height,
            distance: Some(dist_m),
        }],
        fallback: false,
    })
}

// ---- INCA nowcast (+3 h, 15 min) ----

#[cfg(test)]
fn parse_nowcast(body: &str) -> ApiResult<Vec<(String, f64)>> {
    let resp: TsResp = serde_json::from_str(body).map_err(|e| format!("parse failed: {e}"))?;
    let data = param(&resp, "rr");
    Ok(resp.timestamps.iter().zip(data.iter())
        .filter_map(|(t, v)| v.map(|x| (t.clone(), x)))
        .collect())
}

pub fn rain_nowcast(lat: f64, lon: f64, now: DateTime<Utc>) -> ApiResult<Option<Nowcast>> {
    let resp: TsResp = get_json_url_limited(
        &format!("{HUB}/timeseries/forecast/nowcast-v1-15min-1km"),
        &[
            ("lat_lon", format!("{lat},{lon}")),
            ("parameters", "rr".to_string()),
            ("output_format", "geojson".to_string()),
        ],
        BODY_LIMIT,
    )?;
    let series: Vec<(String, f64)> = resp.timestamps.iter()
        .zip(param(&resp, "rr").iter())
        .filter_map(|(t, v)| v.map(|x| (t.clone(), x)))
        .collect();
    Ok(nowcast_from_series(&series, lat, lon, now))
}

fn nowcast_from_series(series: &[(String, f64)], lat: f64, lon: f64, now: DateTime<Utc>) -> Option<Nowcast> {
    // INCA `rr` is the precipitation sum per 15-minute interval (kg/m² = mm).
    let mut samples: Vec<(DateTime<chrono::FixedOffset>, i16)> = Vec::new();
    for (ts, amount) in series {
        let parsed = crate::api::parse_ts(ts)
            .map(|p| crate::provider::to_local_dt(p.with_timezone(&Utc), ProviderId::GeoSphere, lat, lon))?;
        if parsed.with_timezone(&Utc) < now - chrono::Duration::minutes(30) {
            continue;
        }
        samples.push((parsed, (amount * 100.0).round() as i16));
    }
    if samples.len() < 2 {
        return None;
    }
    nowcast_from_samples(samples, now)
}

// ---- ZAMG warnings (EPSG:31287 polygons) ----

#[derive(Debug, Deserialize)]
struct ZamgResp {
    #[serde(default)]
    geometry: Option<ZamgGeom>,
    #[serde(default)]
    properties: ZamgProps,
}

#[derive(Debug, Default, Deserialize)]
struct ZamgGeom {
    #[serde(default, rename = "type")]
    kind: String,
    #[serde(default)]
    coordinates: serde_json::Value,
}

#[derive(Debug, Default, Deserialize)]
struct ZamgProps {
    #[serde(default)]
    location: Option<ZamgLocation>,
    #[serde(default)]
    warnings: Vec<ZamgWarning>,
}

#[derive(Debug, Default, Deserialize)]
struct ZamgLocation {
    #[serde(default)]
    properties: ZamgLocProps,
}

#[derive(Debug, Default, Deserialize)]
struct ZamgLocProps {
    #[serde(default)]
    name: String,
}

#[derive(Debug, Deserialize)]
struct ZamgWarning {
    #[serde(default)]
    properties: ZamgWarningProps,
}

#[derive(Debug, Default, Deserialize)]
struct ZamgWarningProps {
    #[serde(default)]
    warnid: i64,
    #[serde(default)]
    text: String,
    #[serde(default)]
    auswirkungen: Option<String>,
    #[serde(default)]
    empfehlungen: Option<String>,
    #[serde(default)]
    warnstufeid: Option<i64>,
    #[serde(default)]
    rawinfo: Option<ZamgRaw>,
}

#[derive(Debug, Deserialize)]
struct ZamgRaw {
    #[serde(default)]
    start: Option<String>,
    #[serde(default)]
    end: Option<String>,
}

fn zamg_lang() -> &'static str {
    match crate::i18n::lang() {
        crate::i18n::Lang::De => "de",
        crate::i18n::Lang::En => "en",
    }
}

fn fetch_zamg(lat: f64, lon: f64) -> ApiResult<ZamgResp> {
    let lang = zamg_lang();
    let body = crate::provider::cached_get_bytes(
        "https://warnungen.zamg.at/wsapp/api/getWarningsForCoords",
        &[
            ("lon", lon.to_string()),
            ("lat", lat.to_string()),
            ("lang", lang.to_string()),
        ],
        BODY_LIMIT,
        std::time::Duration::from_secs(60),
    )?;
    serde_json::from_slice(&body).map_err(|e| format!("parse failed: {e}"))
}

fn epoch_rfc3339(epoch_str: &str) -> Option<String> {
    let secs: i64 = epoch_str.trim().parse().ok()?;
    DateTime::<Utc>::from_timestamp(secs, 0).map(|d| d.to_rfc3339())
}

pub fn alerts(lat: f64, lon: f64) -> ApiResult<crate::api::AlertsResponse> {
    let resp = fetch_zamg(lat, lon)?;
    let de = matches!(crate::i18n::lang(), crate::i18n::Lang::De);
    let area = resp.properties.location.as_ref().map(|l| l.properties.name.clone());
    let mut alerts = Vec::new();
    for item in &resp.properties.warnings {
        let w = &item.properties;
        let severity = match w.warnstufeid.unwrap_or(1) {
            4 => "extreme",
            3 => "severe",
            2 => "moderate",
            _ => "minor",
        }
        .to_string();
        let (onset, expires) = match &w.rawinfo {
            Some(raw) => (
                raw.start.as_deref()
                    .and_then(epoch_rfc3339)
                    .map(|s| crate::provider::to_local_rfc3339(&s, ProviderId::GeoSphere, lat, lon))
                    .unwrap_or_default(),
                raw.end.as_deref()
                    .and_then(epoch_rfc3339)
                    .map(|s| crate::provider::to_local_rfc3339(&s, ProviderId::GeoSphere, lat, lon)),
            ),
            None => (String::new(), None),
        };
        let headline = w.text.clone();
        alerts.push(crate::api::Alert {
            id: w.warnid,
            severity: Some(severity),
            onset,
            expires,
            event_de: if de { Some(headline.clone()) } else { None },
            event_en: if de { None } else { Some(headline.clone()) },
            headline_de: if de { Some(headline.clone()) } else { None },
            headline_en: if de { None } else { Some(headline) },
            description_de: if de { w.auswirkungen.clone() } else { None },
            description_en: if de { None } else { w.auswirkungen.clone() },
            instruction_de: if de { w.empfehlungen.clone() } else { None },
            instruction_en: if de { None } else { w.empfehlungen.clone() },
            source: crate::api::AlertSource::Dwd,
            is_civil: Some(false),
            alert_source_label: Some("GeoSphere".to_string()),
            external_id: Some(w.warnid.to_string()),
            area_desc: area.clone(),
            sender_name: Some("GeoSphere Austria".to_string()),
            is_cancel: false,
        });
    }
    Ok(crate::api::AlertsResponse {
        alerts,
        location: None,
        civil_failed: false,
    })
}

/// EPSG:31287 (MGI / Austria Lambert) inverse, Bessel ellipsoid.
fn lcc31287_inverse(x: f64, y: f64) -> (f64, f64) {
    let a: f64 = 6377397.155;
    let f: f64 = 1.0 / 299.1528128;
    let e2: f64 = f * (2.0 - f);
    let e: f64 = e2.sqrt();
    let lat1 = 46.0f64.to_radians();
    let lat2 = 49.0f64.to_radians();
    let lat0 = 47.5f64.to_radians();
    // Central meridian 31° Ferro = 13.3333° Greenwich.
    let lon0: f64 = (31.0f64 - 17.6666666667f64).to_radians();
    let (x0, y0) = (400_000.0, 400_000.0);
    let m = |phi: f64| phi.cos() / (1.0 - e2 * phi.sin().powi(2)).sqrt();
    let t = |phi: f64| {
        (std::f64::consts::FRAC_PI_4 - phi / 2.0).tan()
            / ((1.0 - e * phi.sin()) / (1.0 + e * phi.sin())).powf(e / 2.0)
    };
    let n = (m(lat1) / m(lat2)).ln() / (t(lat1) / t(lat2)).ln();
    let big_f = m(lat1) / (n * t(lat1).powf(n));
    let rho0 = a * big_f * t(lat0).powf(n);
    let rho = ((x - x0).powi(2) + (rho0 - (y - y0)).powi(2)).sqrt();
    let theta = (x - x0).atan2(rho0 - (y - y0));
    let tt = (rho / (a * big_f)).powf(1.0 / n);
    let mut phi = std::f64::consts::FRAC_PI_2 - 2.0 * tt.atan();
    for _ in 0..12 {
        phi = std::f64::consts::FRAC_PI_2
            - 2.0 * (tt * ((1.0 - e * phi.sin()) / (1.0 + e * phi.sin())).powf(e / 2.0)).atan();
    }
    (phi.to_degrees(), (lon0 + theta / n).to_degrees())
}

fn convert_ring(coords: &serde_json::Value) -> Option<Vec<(f64, f64)>> {
    let pts = coords.as_array()?;
    let mut ring = Vec::with_capacity(pts.len());
    for p in pts {
        let xy = p.as_array()?;
        let (x, y) = (xy.first()?.as_f64()?, xy.get(1)?.as_f64()?);
        ring.push(lcc31287_inverse(x, y));
    }
    (ring.len() >= 3).then_some(ring)
}

fn zamg_polygons(resp: &ZamgResp) -> Vec<WarningPoly> {
    let Some(geom) = &resp.geometry else { return Vec::new() };
    let mut polys = Vec::new();
    let mut add_rings = |coords: &serde_json::Value| {
        if let Some(arr) = coords.as_array() {
            for poly in arr {
                if let Some(rings_arr) = poly.as_array() {
                    // rings_arr[0] is the exterior ring.
                    if let Some(outer) = rings_arr.first().and_then(convert_ring) {
                        let mut rings = vec![outer];
                        for hole in rings_arr.iter().skip(1) {
                            if let Some(r) = convert_ring(hole) {
                                rings.push(r);
                            }
                        }
                        if let Some(first) = rings.first() {
                            let (mut min_lat, mut max_lat) = (f64::INFINITY, f64::NEG_INFINITY);
                            let (mut min_lon, mut max_lon) = (f64::INFINITY, f64::NEG_INFINITY);
                            for &(la, lo) in first {
                                min_lat = min_lat.min(la);
                                max_lat = max_lat.max(la);
                                min_lon = min_lon.min(lo);
                                max_lon = max_lon.max(lo);
                            }
                            polys.push(WarningPoly {
                                bbox: (min_lat, max_lat, min_lon, max_lon),
                                rings,
                            });
                        }
                    }
                }
            }
        }
    };
    match geom.kind.as_str() {
        "MultiPolygon" => add_rings(&geom.coordinates),
        "Polygon" => {
            // Wrap a single polygon as a one-element multipolygon.
            let wrapped = serde_json::json!([geom.coordinates.clone()]);
            add_rings(&wrapped);
        }
        _ => {}
    }
    polys
}

pub fn warning_map(lat: f64, lon: f64) -> ApiResult<WarningMap> {
    let resp = fetch_zamg(lat, lon)?;
    let polys = zamg_polygons(&resp);
    if polys.is_empty() {
        return Ok(WarningMap::default());
    }
    let mut areas = Vec::new();
    for item in &resp.properties.warnings {
        let w = &item.properties;
        let severity = match w.warnstufeid.unwrap_or(1) {
            4 => "extreme",
            3 => "severe",
            2 => "moderate",
            _ => "minor",
        };
        let (r, g, b) = crate::alerts::severity_color(Some(severity));
        areas.push(WarningArea {
            event: w.text.clone(),
            severity: severity.to_string(),
            color: (r, g, b),
            headline: w.text.clone(),
            description: w.auswirkungen.clone().unwrap_or_default(),
            instruction: w.empfehlungen.clone(),
            expires: w.rawinfo.as_ref()
                .and_then(|raw| raw.end.as_deref())
                .and_then(epoch_rfc3339)
                .map(|s| crate::provider::to_local_rfc3339(&s, ProviderId::GeoSphere, lat, lon)),
            polygons: polys.clone(),
        });
    }
    areas.sort_by_key(|a| crate::alerts::severity_rank(Some(&a.severity)));
    Ok(WarningMap { areas })
}

// ---- SPARTACUS daily history (synthesised hourly records) ----

pub fn history_day(lat: f64, lon: f64, date: &str) -> ApiResult<Option<WeatherResponse>> {
    let resp: TsResp = get_json_url_limited(
        &format!("{HUB}/timeseries/historical/spartacus-v3-1d-1km"),
        &[
            ("lat_lon", format!("{lat},{lon}")),
            ("parameters", "TM,TN,TX,RR,SA".to_string()),
            ("start", date.to_string()),
            ("end", date.to_string()),
            ("output_format", "geojson".to_string()),
        ],
        BODY_LIMIT,
    )?;
    let tm = at(param(&resp, "TM"), 0);
    let tn = at(param(&resp, "TN"), 0);
    let tx = at(param(&resp, "TX"), 0);
    if tm.is_none() && tn.is_none() && tx.is_none() {
        return Ok(None);
    }
    let off = crate::provider::local_date_offset(ProviderId::GeoSphere, lat, lon, date);
    let rec = |hour: u32, temperature: Option<f64>, precip: Option<f64>, sunshine_min: Option<f64>| WeatherRecord {
        timestamp: crate::provider::local_stamp(date, hour, off),
        temperature,
        precipitation: precip,
        precipitation_probability: None,
        relative_humidity: None,
        condition: None,
        icon: None,
        solar: None,
        sunshine: sunshine_min,
        wind_speed: None,
        wind_direction: None,
        wind_gust_speed: None,
    };
    Ok(Some(WeatherResponse {
        weather: vec![
            rec(3, tn, Some(0.0), None),
            rec(12, tm, Some(0.0), at(param(&resp, "SA"), 0).map(|s| s / 60.0)),
            rec(15, tx, at(param(&resp, "RR"), 0), None),
        ],
        fallback: false,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nwp_fixture() {
        let body = include_str!("../../../../tests/fixtures/geosphere_nwp.json");
        let records = parse_nwp(body, 48.21, 16.37).unwrap();
        assert!(records.len() > 24, "records={}", records.len());
        assert!(records.iter().any(|r| r.temperature.is_some()));
        assert!(records.iter().any(|r| r.wind_speed.is_some_and(|w| w > 0.0)));
        assert!(records.iter().all(|r| r.icon.as_deref().is_some_and(|i| !i.is_empty())));
        // Seconds-less Austrian stamps must parse and land in local time.
        assert!(records.iter().all(|r| crate::api::parse_ts(&r.timestamp).is_some()));
        assert!(records[0].timestamp.ends_with("+01:00") || records[0].timestamp.ends_with("+02:00"));
        assert!(!crate::daily::aggregate(&records).is_empty());
    }

    #[test]
    fn parses_tawes_and_nowcast_fixtures() {
        let resp = parse_tawes(include_str!("../../../../tests/fixtures/geosphere_tawes.json")).unwrap();
        assert!(at(param(&resp, "TL"), 0).is_some());
        assert!(at(param(&resp, "FF"), 0).is_some());
        let series = parse_nowcast(include_str!("../../../../tests/fixtures/geosphere_nowcast.json")).unwrap();
        assert!(series.len() >= 8);
        // rr is a per-interval sum in mm (values may dip between intervals).
        assert!(series.iter().all(|(_, v)| *v >= 0.0));
        let now = crate::api::parse_ts("2026-12-13T13:15:00Z").unwrap().with_timezone(&Utc);
        assert!(matches!(
            nowcast_from_series(&series, 48.21, 16.37, now),
            Some(Nowcast::Starting { .. })
        ));
        // A regular dry quarter-hour series is covered for the whole window.
        let dry: Vec<(String, f64)> = (0..=8)
            .map(|i| ((now + chrono::Duration::minutes(15 * i)).to_rfc3339(), 0.0))
            .collect();
        assert_eq!(nowcast_from_series(&dry, 48.21, 16.37, now), Some(Nowcast::Dry));
    }

    #[test]
    fn zamg_warnings_convert_to_wien() {
        let body = include_str!("../../../../tests/fixtures/zamg_warnings.json");
        let resp: ZamgResp = serde_json::from_str(body).unwrap();
        assert!(!resp.properties.warnings.is_empty());
        let w = &resp.properties.warnings[0].properties;
        assert_eq!(w.warnid, 4894);
        assert!(!w.text.is_empty());
        assert!(w.auswirkungen.is_some());
        assert!(w.rawinfo.as_ref().and_then(|r| r.start.as_deref()).is_some());
        let polys = zamg_polygons(&resp);
        assert!(!polys.is_empty());
        let (min_lat, max_lat, min_lon, max_lon) = polys[0].bbox;
        // Stephansdom, Vienna: must fall inside the Innere Stadt polygon.
        assert!(min_lat < 48.21 && 48.21 < max_lat, "lat bbox {min_lat}..{max_lat}");
        assert!(min_lon < 16.373 && 16.373 < max_lon, "lon bbox {min_lon}..{max_lon}");
    }

    #[test]
    fn lcc31287_roundtrip_wien() {
        let (lat, lon) = lcc31287_inverse(625350.0, 482209.0);
        assert!((lat - 48.200).abs() < 0.01, "lat={lat}");
        assert!((lon - 16.367).abs() < 0.01, "lon={lon}");
    }

    #[test]
    fn spartacus_fixture_synthesises_a_day() {
        let resp: TsResp = serde_json::from_str(include_str!("../../../../tests/fixtures/geosphere_spartacus.json")).unwrap();
        let tn = at(param(&resp, "TN"), 0);
        let tx = at(param(&resp, "TX"), 0);
        let rr = at(param(&resp, "RR"), 0);
        assert!(tn.is_some() && tx.is_some() && rr.is_some(), "TN={tn:?} TX={tx:?} RR={rr:?}");
        assert!(tn.unwrap() <= tx.unwrap());
    }
}
