//! Finnish Meteorological Institute client: HARMONIE/ECMWF forecasts via
//! OGC EDR CoverageJSON, WFS station observations + lightning (simple
//! GML parsed with a targeted scanner — no XML dependency), and CAP
//! weather warnings from the Atom feed.
//!
//! shortcut: radar is not served (FMI WMS is evaluation-only in their
//! ToS; GeoTIFF download + TIFF decoding is out of scope here).

use crate::api::{
    ApiResult, CurrentResponse, CurrentWeather, WeatherRecord, WeatherResponse,
    WeatherSource, get_bytes_url, get_json_url_limited,
};
use crate::pollen::distance_km;
use crate::provider::{CovResp, ProviderId, cov_at, cov_series, forecast_icon_from_metrics};
use crate::storms::{StormCell, StormData};
use crate::warning_map::{WarningArea, WarningMap, WarningPoly};
use chrono::{DateTime, Duration, Utc};
use std::collections::{BTreeMap, HashSet};

const EDR: &str = "https://opendata.fmi.fi/edr/collections";
const WFS: &str = "https://opendata.fmi.fi/wfs";
const BODY_LIMIT: u64 = 12 * 1024 * 1024;

// ---- tiny XML scanners (BsWfs simple + CAP Atom) ----

fn xml_unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

fn tag_text(block: &str, tag: &str) -> Option<String> {
    // Handles <BsWfs:Time>..</BsWfs:Time>, <Time>..</Time>, <gml:pos ..>..</gml:pos>.
    for prefix in ["<BsWfs:", "<gml:", "<om:", "<"] {
        let open = format!("{prefix}{tag}>");
        let open_attr = format!("{prefix}{tag} ");
        if let Some(i) = block.find(&open) {
            let rest = &block[i + open.len()..];
            let end = rest.find('<')?;
            return Some(xml_unescape(rest[..end].trim()));
        }
        if let Some(i) = block.find(&open_attr) {
            let rest = &block[i..];
            let gt = rest.find('>')?;
            let after = &rest[gt + 1..];
            let end = after.find('<')?;
            return Some(xml_unescape(after[..end].trim()));
        }
    }
    None
}

fn tag_f64(block: &str, tag: &str) -> Option<f64> {
    let v: f64 = tag_text(block, tag)?.parse().ok()?;
    v.is_finite().then_some(v)
}

#[derive(Debug, Clone)]
struct ObsElement {
    lat: f64,
    lon: f64,
    time: String,
    name: String,
    value: Option<f64>,
}

fn parse_bswfs(xml: &str) -> Vec<ObsElement> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<BsWfs:BsWfsElement") {
        let full = &rest[start..];
        let Some(end) = full.find("</BsWfs:BsWfsElement>") else { break };
        let after = &full[end..];
        let block = &full[..end];
        if let (Some(pos), Some(time), Some(name)) = (
            tag_text(block, "pos"),
            tag_text(block, "Time"),
            tag_text(block, "ParameterName"),
        ) {
            let mut parts = pos.split_whitespace();
            if let (Some(lat), Some(lon)) = (parts.next(), parts.next()) {
                if let (Ok(lat), Ok(lon)) = (lat.parse(), lon.parse()) {
                    out.push(ObsElement {
                        lat,
                        lon,
                        time,
                        name,
                        value: tag_f64(block, "ParameterValue"),
                    });
                }
            }
        }
        rest = after;
    }
    out
}

type ObsGroup = BTreeMap<String, f64>;

fn group_observations(elements: &[ObsElement]) -> Vec<(f64, f64, String, ObsGroup)> {
    let mut map: BTreeMap<(String, String, String), (f64, f64, ObsGroup)> = BTreeMap::new();
    for e in elements {
        let key = (
            format!("{:.5}", e.lat),
            format!("{:.5}", e.lon),
            e.time.clone(),
        );
        let entry = map.entry(key).or_insert_with(|| (e.lat, e.lon, BTreeMap::new()));
        if let Some(v) = e.value {
            entry.2.insert(e.name.clone(), v);
        }
    }
    map.into_iter()
        .map(|((_, _, time), (lat, lon, params))| (lat, lon, time, params))
        .collect()
}

// ---- EDR forecasts ----

fn edr_position(collection: &str, lat: f64, lon: f64, start: DateTime<Utc>, end: DateTime<Utc>, params: &[&str])
    -> ApiResult<CovResp>
{
    let fmt = |t: DateTime<Utc>| t.format("%Y-%m-%dT%H:%M:%SZ").to_string();
    get_json_url_limited(
        &format!("{EDR}/{collection}/position"),
        &[
            ("coords", format!("POINT({lon:.4} {lat:.4})")),
            ("datetime", format!("{}/{}", fmt(start), fmt(end))),
            ("parameter-name", params.join(",")),
            ("f", "CoverageJSON".to_string()),
        ],
        BODY_LIMIT,
    )
}

fn harmonie_records(resp: &CovResp, lat: f64, lon: f64) -> Vec<WeatherRecord> {
    let times = &resp.domain.axes.t.values;
    let temp = cov_series(resp, "temperature");
    let dew = cov_series(resp, "dewpoint");
    let rh = cov_series(resp, "humidity");
    let wind = cov_series(resp, "windspeedms");
    let dir = cov_series(resp, "winddirection");
    let gust = cov_series(resp, "windgust");
    let precip = cov_series(resp, "precipitation1h");
    let cloud = cov_series(resp, "totalcloudcover");
    let rad = cov_series(resp, "radiationglobal");
    times.iter().enumerate().map(|(i, ts)| {
        let (condition, icon) = forecast_icon_from_metrics(
            cov_at(temp, i), cov_at(precip, i), cov_at(cloud, i), ts, lon,
        );
        WeatherRecord {
            timestamp: crate::provider::to_local_rfc3339(ts, ProviderId::Fmi, lat, lon),
            temperature: cov_at(temp, i),
            precipitation: cov_at(precip, i),
            precipitation_probability: None,
            relative_humidity: cov_at(rh, i).or_else(|| match (cov_at(temp, i), cov_at(dew, i)) {
                (Some(t), Some(d)) => Some(rh_from_dew(t, d)),
                _ => None,
            }),
            condition: Some(condition),
            icon: Some(icon),
            solar: cov_at(rad, i).map(|w| w / 1000.0),
            sunshine: None,
            wind_speed: cov_at(wind, i).map(|w| w * 3.6),
            wind_direction: cov_at(dir, i),
            wind_gust_speed: cov_at(gust, i).map(|w| w * 3.6),
        }
    }).collect()
}

fn rh_from_dew(temp_c: f64, dew_c: f64) -> f64 {
    // Magnus approximation purely to fill the humidity tile when RH is absent.
    let es = |t: f64| ((17.625 * t) / (243.04 + t)).exp();
    (100.0 * es(dew_c) / es(temp_c)).clamp(0.0, 100.0)
}

fn ecmwf_records(resp: &CovResp, lat: f64, lon: f64) -> Vec<WeatherRecord> {
    let times = &resp.domain.axes.t.values;
    let temp = cov_series(resp, "temperature");
    let rh = cov_series(resp, "humidity");
    let precip = cov_series(resp, "precipitation1h");
    let u = cov_series(resp, "windums");
    let v = cov_series(resp, "windvms");
    times.iter().enumerate().map(|(i, ts)| {
        let (wind_speed, wind_dir) = match (cov_at(u, i), cov_at(v, i)) {
            (Some(uu), Some(vv)) => {
                let speed = (uu * uu + vv * vv).sqrt() * 3.6;
                let dir = ((-uu).atan2(-vv)).to_degrees().rem_euclid(360.0);
                (Some(speed), Some(dir))
            }
            _ => (None, None),
        };
        let (condition, icon) = forecast_icon_from_metrics(cov_at(temp, i), cov_at(precip, i), None, ts, lon);
        WeatherRecord {
            timestamp: crate::provider::to_local_rfc3339(ts, ProviderId::Fmi, lat, lon),
            temperature: cov_at(temp, i),
            precipitation: cov_at(precip, i),
            precipitation_probability: None,
            relative_humidity: cov_at(rh, i),
            condition: Some(condition),
            icon: Some(icon),
            solar: None,
            sunshine: None,
            wind_speed,
            wind_direction: wind_dir,
            wind_gust_speed: None,
        }
    }).collect()
}

pub fn weather(lat: f64, lon: f64) -> ApiResult<WeatherResponse> {
    let now = Utc::now();
    let start = now - Duration::hours(2);
    let harm_end = start + Duration::hours(56);
    let mut records: Vec<WeatherRecord> = Vec::new();
    let mut last_err: Option<String> = None;
    match edr_position(
        "harmonie_scandinavia_surface", lat, lon, start, harm_end,
        &["temperature", "dewpoint", "humidity", "pressure", "windspeedms", "winddirection", "windgust", "totalcloudcover", "precipitation1h", "radiationglobal"],
    ) {
        Ok(resp) => records = harmonie_records(&resp, lat, lon),
        Err(e) => last_err = Some(e),
    }
    let last_ts = records.last().and_then(|r| crate::api::parse_ts(&r.timestamp)).map(|t| t.with_timezone(&Utc));
    // Start after the last HARMONIE step so the boundary hour is not doubled.
    let ecmwf_start = last_ts.map(|t| t + Duration::hours(1)).unwrap_or(start);
    match edr_position(
        "ecmwf", lat, lon, ecmwf_start, ecmwf_start + Duration::days(10),
        &["temperature", "humidity", "pressure", "precipitation1h", "windums", "windvms"],
    ) {
        Ok(resp) => records.extend(ecmwf_records(&resp, lat, lon)),
        Err(e) => last_err = Some(e),
    }
    records.sort_by(|a, b| a.timestamp.cmp(&b.timestamp));
    if records.is_empty() {
        return Err(last_err.unwrap_or_else(|| "no FMI forecast data".into()));
    }
    Ok(WeatherResponse { weather: records, fallback: false })
}

// ---- WFS station observations (current + history) ----

const OBS_PARAMS: &str = "temperature,dewpoint,humidity,pressure,windspeedms,winddirection,visibility,precipitation1h";

fn fetch_observations(lat: f64, lon: f64, start: DateTime<Utc>, end: DateTime<Utc>) -> ApiResult<Vec<(f64, f64, String, ObsGroup)>> {
    let fmt = |t: DateTime<Utc>| t.format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let body = get_bytes_url(
        WFS,
        &[
            ("request", "getFeature".to_string()),
            ("storedquery_id", "fmi::observations::weather::simple".to_string()),
            ("bbox", format!("{},{},{},{}", lon - 0.5, lat - 0.5, lon + 0.5, lat + 0.5)),
            ("parameters", OBS_PARAMS.to_string()),
            ("starttime", fmt(start)),
            ("endtime", fmt(end)),
            ("timestep", "60".to_string()),
        ],
        BODY_LIMIT,
    )?;
    let xml = String::from_utf8_lossy(&body).into_owned();
    Ok(group_observations(&parse_bswfs(&xml)))
}

fn nearest_group<'a>(
    groups: &'a [(f64, f64, String, ObsGroup)],
    lat: f64,
    lon: f64,
    need_temp: bool,
) -> Option<&'a (f64, f64, String, ObsGroup)> {
    groups.iter()
        .filter(|(_, _, _, m)| !need_temp || m.contains_key("temperature"))
        .min_by_key(|(slat, slon, _, _)| (distance_km(lat, lon, *slat, *slon) * 1000.0) as i64)
        .and_then(|nearest| {
            // Latest group of that station (same coords).
            groups.iter()
                .filter(|(slat, slon, _, _)| *slat == nearest.0 && *slon == nearest.1)
                .max_by(|a, b| a.2.cmp(&b.2))
        })
}

pub fn current_weather(lat: f64, lon: f64) -> ApiResult<CurrentResponse> {
    let now = Utc::now();
    let groups = fetch_observations(lat, lon, now - Duration::hours(2), now + Duration::minutes(15))?;
    let (slat, slon, time, m) = nearest_group(&groups, lat, lon, true)
        .ok_or("no FMI observation station nearby")?;
    let (condition, icon) = crate::provider::current_icon(
        m.get("temperature").copied(),
        m.get("precipitation1h").copied(),
        m.get("visibility").copied(),
        None,
        lon,
    );
    Ok(CurrentResponse {
        weather: CurrentWeather {
            timestamp: crate::provider::to_local_rfc3339(time, ProviderId::Fmi, lat, lon),
            source_id: None,
            icon,
            condition,
            temperature: m.get("temperature").copied(),
            dew_point: m.get("dewpoint").copied(),
            relative_humidity: m.get("humidity").copied(),
            pressure_msl: m.get("pressure").copied(),
            visibility: m.get("visibility").copied(),
            cloud_cover: None,
            precipitation_60: m.get("precipitation1h").copied(),
            sunshine_60: None,
            solar_60: None,
            wind_speed_10: m.get("windspeedms").copied().map(|w| w * 3.6),
            wind_direction_10: m.get("winddirection").copied(),
            wind_gust_speed_10: None,
        },
        sources: vec![WeatherSource {
            id: -1,
            station_name: Some(format!("{slat:.2}°N, {slon:.2}°E")),
            height: None,
            distance: Some(distance_km(lat, lon, *slat, *slon) * 1000.0),
        }],
        fallback: false,
    })
}

pub fn history_day(lat: f64, lon: f64, date: &str) -> ApiResult<Option<WeatherResponse>> {
    let day = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d")
        .map_err(|e| format!("bad date: {e}"))?;
    // The requested calendar date is a Finnish wall-clock date, so the UTC
    // window starts at local midnight.
    let off = crate::provider::local_date_offset(ProviderId::Fmi, lat, lon, date);
    let local_midnight = day.and_hms_opt(0, 0, 0).expect("midnight");
    let start = local_midnight - Duration::seconds(off.local_minus_utc() as i64);
    let groups = fetch_observations(lat, lon, start.and_utc(), start.and_utc() + Duration::days(1))?;
    // Nearest station with temperature data that day.
    let station = groups.iter()
        .filter(|(_, _, _, m)| m.contains_key("temperature"))
        .min_by_key(|(slat, slon, _, _)| (distance_km(lat, lon, *slat, *slon) * 1000.0) as i64)
        .map(|(slat, slon, _, _)| (*slat, *slon));
    let Some((slat, slon)) = station else { return Ok(None) };
    let records: Vec<WeatherRecord> = groups.iter()
        .filter(|(la, lo, _, _)| *la == slat && *lo == slon)
        .map(|(_, _, time, m)| WeatherRecord {
            timestamp: crate::provider::to_local_rfc3339(time, ProviderId::Fmi, lat, lon),
            temperature: m.get("temperature").copied(),
            precipitation: m.get("precipitation1h").copied(),
            precipitation_probability: None,
            relative_humidity: m.get("humidity").copied(),
            condition: None,
            icon: None,
            solar: None,
            sunshine: None,
            wind_speed: m.get("windspeedms").copied().map(|w| w * 3.6),
            wind_direction: m.get("winddirection").copied(),
            wind_gust_speed: None,
        })
        .collect();
    if records.is_empty() {
        Ok(None)
    } else {
        Ok(Some(WeatherResponse { weather: records, fallback: false }))
    }
}

// ---- lightning (WFS simple, one element per strike parameter) ----

fn parse_lightning_xml(xml: &str, now: DateTime<Utc>) -> StormData {
    let elements = parse_bswfs(xml);
    let mut seen: HashSet<(String, String, String)> = HashSet::new();
    let mut cells: BTreeMap<i64, Vec<StormCell>> = BTreeMap::new();
    for e in elements {
        if e.name != "multiplicity" && e.name != "peak_current" {
            continue;
        }
        let key = (e.time.clone(), format!("{:.5}", e.lat), format!("{:.5}", e.lon));
        if !seen.insert(key) {
            continue;
        }
        let Some(ts) = crate::api::parse_ts(&e.time) else { continue };
        let ts_utc = ts.with_timezone(&Utc);
        if ts_utc >= now - Duration::minutes(130) && ts_utc <= now + Duration::minutes(5) {
            let bucket = crate::storms::bucket_epoch(ts_utc.timestamp());
            cells.entry(bucket).or_default().push(StormCell { lat: e.lat, lon: e.lon });
        }
    }
    StormData::from_parts(cells, BTreeMap::new())
}

fn fetch_lightning(lat: f64, lon: f64, now: DateTime<Utc>, radius_deg: f64) -> ApiResult<StormData> {
    let fmt = |t: DateTime<Utc>| t.format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let body = get_bytes_url(
        WFS,
        &[
            ("request", "getFeature".to_string()),
            ("storedquery_id", "fmi::observations::lightning::simple".to_string()),
            ("bbox", format!("{},{},{},{}", lon - radius_deg, lat - radius_deg, lon + radius_deg, lat + radius_deg)),
            ("parameters", "multiplicity".to_string()),
            ("starttime", fmt(now - Duration::minutes(130))),
            ("endtime", fmt(now)),
            ("timestep", "1".to_string()),
        ],
        8 * 1024 * 1024,
    )?;
    Ok(parse_lightning_xml(&String::from_utf8_lossy(&body), now))
}

pub fn storms(lat: f64, lon: f64, now: DateTime<Utc>) -> ApiResult<StormData> {
    fetch_lightning(lat, lon, now, 2.5)
}

pub fn storms_local(lat: f64, lon: f64, now: DateTime<Utc>) -> ApiResult<StormData> {
    fetch_lightning(lat, lon, now, 0.3)
}

// ---- CAP warnings (Atom feed with embedded CAP XML) ----

fn cap_entries(xml: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(i) = rest.find("<entry>") {
        let seg = &rest[i..];
        match seg.find("</entry>") {
            Some(j) => {
                out.push(seg[..j].to_string());
                rest = &seg[j..];
            }
            None => break,
        }
    }
    out
}

fn entry_tag(entry: &str, tag: &str) -> Option<String> {
    // First occurrence outside <info> blocks is handled by callers splitting infos.
    tag_text(entry, tag)
}

#[derive(Debug, Clone)]
struct CapInfo {
    language: String,
    event: Option<String>,
    headline: Option<String>,
    description: Option<String>,
    instruction: Option<String>,
    severity: Option<String>,
    onset: Option<String>,
    expires: Option<String>,
    area_desc: Option<String>,
    polygons: Vec<Vec<(f64, f64)>>,
}

fn parse_cap_entry(entry: &str) -> Option<(String, String, bool, Vec<CapInfo>)> {
    // Returns (identifier, msgType, is_cancel, infos).
    let identifier = entry_tag(entry, "identifier")?;
    let msg_type = entry_tag(entry, "msgType").unwrap_or_default();
    let is_cancel = msg_type.eq_ignore_ascii_case("Cancel");
    let mut infos = Vec::new();
    let mut rest = entry;
    while let Some(i) = rest.find("<info>") {
        let seg = &rest[i..];
        let Some(j) = seg.find("</info>") else { break };
        let block = &seg[..j];
        let mut polygons = Vec::new();
        let mut area_rest = block;
        while let Some(k) = area_rest.find("<polygon>") {
            let after = &area_rest[k + "<polygon>".len()..];
            let Some(e) = after.find("</polygon>") else { break };
            let text = &after[..e];
            let ring: Vec<(f64, f64)> = text.split_whitespace().filter_map(|pair| {
                let (la, lo) = pair.split_once(',')?;
                Some((la.trim().parse().ok()?, lo.trim().parse().ok()?))
            }).collect();
            if ring.len() >= 3 {
                polygons.push(ring);
            }
            area_rest = &after[e..];
        }
        infos.push(CapInfo {
            language: tag_text(block, "language").unwrap_or_default(),
            event: tag_text(block, "event"),
            headline: tag_text(block, "headline"),
            description: tag_text(block, "description"),
            instruction: tag_text(block, "instruction"),
            severity: tag_text(block, "severity"),
            onset: tag_text(block, "effective").or_else(|| tag_text(block, "onset")),
            expires: tag_text(block, "expires"),
            area_desc: tag_text(block, "areaDesc"),
            polygons,
        });
        rest = &seg[j..];
    }
    Some((identifier, msg_type, is_cancel, infos))
}

fn cap_polys(infos: &[CapInfo]) -> Vec<WarningPoly> {
    let mut polys = Vec::new();
    for info in infos {
        for ring in &info.polygons {
            let (mut min_lat, mut max_lat) = (f64::INFINITY, f64::NEG_INFINITY);
            let (mut min_lon, mut max_lon) = (f64::INFINITY, f64::NEG_INFINITY);
            for &(la, lo) in ring {
                min_lat = min_lat.min(la);
                max_lat = max_lat.max(la);
                min_lon = min_lon.min(lo);
                max_lon = max_lon.max(lo);
            }
            polys.push(WarningPoly {
                bbox: (min_lat, max_lat, min_lon, max_lon),
                rings: vec![ring.clone()],
            });
        }
    }
    polys
}

fn parse_cap_feed(xml: &str) -> Vec<(String, bool, Vec<CapInfo>)> {
    let mut cancelled: HashSet<String> = HashSet::new();
    let mut parsed: Vec<(String, bool, Vec<CapInfo>, String)> = Vec::new();
    for entry in cap_entries(xml) {
        let references = entry_tag(&entry, "references").unwrap_or_default();
        let Some((identifier, _msg, is_cancel, infos)) = parse_cap_entry(&entry) else {
            continue;
        };
        if is_cancel {
            if let Some(id) = references.split(',').nth(1) {
                cancelled.insert(id.trim().to_string());
            }
            cancelled.insert(identifier.clone());
        }
        parsed.push((identifier, is_cancel, infos, references));
    }
    parsed.into_iter()
        .filter(|(id, is_cancel, _, _)| !is_cancel && !cancelled.contains(id))
        .map(|(id, _, infos, _)| (id, false, infos))
        .collect()
}

fn pick_info<'a>(infos: &'a [CapInfo], prefer_en: bool) -> Option<&'a CapInfo> {
    let en = infos.iter().find(|i| i.language.to_ascii_lowercase().starts_with("en"));
    let first = infos.first();
    if prefer_en { en.or(first) } else { first.or(en) }
}

fn fetch_cap() -> ApiResult<String> {
    let body = crate::provider::cached_get_bytes(
        "https://alerts.fmi.fi/cap/feed/atom_en-GB.xml",
        &[],
        4 * 1024 * 1024,
        std::time::Duration::from_secs(60),
    )?;
    Ok(String::from_utf8_lossy(&body).into_owned())
}

fn alerts_from_cap(feed: &str, lat: f64, lon: f64) -> Vec<crate::api::Alert> {
    let entries = parse_cap_feed(feed);
    let mut out = Vec::new();
    for (identifier, _, infos) in &entries {
        let polys = cap_polys(infos);
        if !polys.is_empty() && !crate::warning_map::point_in_polys(lat, lon, &polys) {
            continue;
        }
        let en_info = infos.iter().find(|i| i.language.to_ascii_lowercase().starts_with("en"));
        let any = pick_info(infos, true);
        let severity = any.and_then(|i| i.severity.clone())
            .map(|s| match s.to_ascii_lowercase().as_str() {
                "extreme" => "extreme".to_string(),
                "severe" => "severe".to_string(),
                "moderate" => "moderate".to_string(),
                _ => "minor".to_string(),
            });
        let en = en_info;
        out.push(crate::api::Alert {
            id: crate::provider::fnv1a_id(identifier),
            severity,
            onset: any.and_then(|i| i.onset.as_deref())
                .map(|ts| crate::provider::to_local_rfc3339(ts, ProviderId::Fmi, lat, lon))
                .unwrap_or_default(),
            expires: any.and_then(|i| i.expires.as_deref())
                .map(|ts| crate::provider::to_local_rfc3339(ts, ProviderId::Fmi, lat, lon)),
            event_de: None,
            event_en: en.and_then(|i| i.event.clone()).or_else(|| any.and_then(|i| i.event.clone())),
            headline_de: None,
            headline_en: en.and_then(|i| i.headline.clone()).or_else(|| any.and_then(|i| i.headline.clone())),
            description_de: None,
            description_en: en.and_then(|i| i.description.clone()).or_else(|| any.and_then(|i| i.description.clone())),
            instruction_de: None,
            instruction_en: en.and_then(|i| i.instruction.clone()).or_else(|| any.and_then(|i| i.instruction.clone())),
            source: crate::api::AlertSource::Dwd,
            is_civil: Some(false),
            alert_source_label: Some("FMI".to_string()),
            external_id: Some(identifier.clone()),
            area_desc: any.and_then(|i| i.area_desc.clone()),
            sender_name: Some("FMI".to_string()),
            is_cancel: false,
        });
    }
    out
}

pub fn alerts(lat: f64, lon: f64) -> ApiResult<crate::api::AlertsResponse> {
    let feed = fetch_cap()?;
    Ok(crate::api::AlertsResponse {
        alerts: alerts_from_cap(&feed, lat, lon),
        location: None,
        civil_failed: false,
    })
}

pub fn warning_map(lat: f64, lon: f64) -> ApiResult<WarningMap> {
    let feed = fetch_cap()?;
    let entries = parse_cap_feed(&feed);
    let mut areas = Vec::new();
    for (_id, _, infos) in &entries {
        let polys = cap_polys(infos);
        if polys.is_empty() {
            continue;
        }
        let any = pick_info(infos, true);
        let severity = any.and_then(|i| i.severity.clone())
            .map(|s| match s.to_ascii_lowercase().as_str() {
                "extreme" => "extreme".to_string(),
                "severe" => "severe".to_string(),
                "moderate" => "moderate".to_string(),
                _ => "minor".to_string(),
            })
            .unwrap_or_else(|| "minor".to_string());
        let (r, g, b) = crate::alerts::severity_color(Some(&severity));
        areas.push(WarningArea {
            event: any.and_then(|i| i.event.clone()).unwrap_or_default(),
            severity,
            color: (r, g, b),
            headline: any.and_then(|i| i.headline.clone()).unwrap_or_default(),
            description: any.and_then(|i| i.description.clone()).unwrap_or_default(),
            instruction: any.and_then(|i| i.instruction.clone()),
            expires: any.and_then(|i| i.expires.as_deref())
                .map(|ts| crate::provider::to_local_rfc3339(ts, ProviderId::Fmi, lat, lon)),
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
    fn parses_observations_fixture() {
        let xml = include_str!("../../../../tests/fixtures/fmi_observations.xml");
        let elements = parse_bswfs(xml);
        assert!(!elements.is_empty());
        let groups = group_observations(&elements);
        assert!(!groups.is_empty());
        assert!(groups.iter().any(|(_, _, _, m)| m.contains_key("temperature")));
    }

    #[test]
    fn parses_harmonie_and_ecmwf_fixtures() {
        let harm: CovResp = serde_json::from_str(include_str!("../../../../tests/fixtures/fmi_harmonie.json")).unwrap();
        let recs = harmonie_records(&harm, 60.17, 24.94);
        assert!(!recs.is_empty());
        assert!(recs.iter().any(|r| r.temperature.is_some()));
        assert!(recs[0].timestamp.ends_with("+02:00"), "{}", recs[0].timestamp);
        let ecmwf: CovResp = serde_json::from_str(include_str!("../../../../tests/fixtures/fmi_ecmwf.json")).unwrap();
        let recs2 = ecmwf_records(&ecmwf, 60.17, 24.94);
        assert!(!recs2.is_empty());
        assert!(recs2.iter().any(|r| r.wind_speed.is_some()));
    }

    #[test]
    fn parses_lightning_fixture() {
        let xml = include_str!("../../../../tests/fixtures/fmi_lightning.xml");
        let now = crate::api::parse_ts("2026-07-15T12:10:00Z").unwrap().with_timezone(&Utc);
        let data = parse_lightning_xml(xml, now);
        // Two distinct strikes (dedupe multiplicity+peak_current elements).
        let total: usize = data.total_cells();
        assert_eq!(total, 2, "strikes={total}");
    }

    #[test]
    fn parses_cap_feed() {
        let xml = include_str!("../../../../tests/fixtures/fmi_cap_atom.xml");
        let entries = parse_cap_feed(xml);
        // Fixture: one Cancel (dropped) + one Update (kept, en-GB info present).
        assert_eq!(entries.len(), 1, "entries={entries:?}");
        assert!(entries[0].2.iter().any(|i| i.language == "en-GB"));
        assert_eq!(cap_entries(xml).len(), 2);
        let polys = cap_polys(&entries[0].2);
        let ring = &polys[0].rings[0];
        let lat = ring.iter().map(|p| p.0).sum::<f64>() / ring.len() as f64;
        let lon = ring.iter().map(|p| p.1).sum::<f64>() / ring.len() as f64;
        let alerts = alerts_from_cap(xml, lat, lon);
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].alert_source_label.as_deref(), Some("FMI"));
        assert!(alerts[0].event_de.is_none() && alerts[0].headline_de.is_none());
        assert!(alerts[0].onset.ends_with("+02:00") || alerts[0].onset.ends_with("+03:00"), "{}", alerts[0].onset);
    }
}
