//! Estonian Environment Agency (Keskkonnaagentuur / Ilmateenistus).
//!
//! Supplies XML station observations (`observations.php`), a 4-day XML text
//! forecast (`forecast.php`), official UV from the observation feed, and
//! county warnings (`hoiatus.php`) merged with the shared MeteoAlarm Estonia
//! polygons without duplicates. The hourly forecast comes from Open-Meteo.

use crate::api::{
    Alert, AlertSource, AlertsResponse, ApiResult, CurrentResponse, CurrentWeather,
    WeatherResponse, WeatherSource, parse_ts,
};
use crate::provider::{ProviderId, cached_get_bytes};
use crate::report::{DwdReport, ReportForecast};
use crate::uv::OfficialUvReport;
use chrono::{DateTime, Duration, FixedOffset, NaiveDate, NaiveTime, TimeZone, Utc};
use std::time::Duration as StdDuration;

const OBS_URL: &str = "https://www.ilmateenistus.ee/ilma_andmed/xml/observations.php";
const FORECAST_URL: &str = "https://www.ilmateenistus.ee/ilma_andmed/xml/forecast.php";
const WARN_URL: &str = "https://www.ilmateenistus.ee/ilma_andmed/xml/hoiatus.php";
const BODY_LIMIT: u64 = 4 * 1024 * 1024;
const OBS_TTL: StdDuration = StdDuration::from_secs(600);

#[derive(Clone)]
struct ObsStation {
    name: String,
    lat: f64,
    lon: f64,
    temperature: Option<f64>,
    humidity: Option<f64>,
    pressure: Option<f64>,
    visibility_m: Option<f64>,
    precipitation: Option<f64>,
    wind_speed: Option<f64>,
    wind_direction: Option<f64>,
    wind_gust: Option<f64>,
    phenomenon: String,
    uvindex: Option<f64>,
    global_radiation: Option<f64>,
}

fn parse_number(block: &str, tag: &str) -> Option<f64> {
    let raw = crate::provider::xml::text(block, tag)?;
    let value: f64 = raw.trim().replace(',', ".").parse().ok()?;
    value.is_finite().then_some(value)
}

/// The observation feed carries one shared Unix-seconds timestamp on the root
/// `<observations timestamp="...">` tag.
fn observations_timestamp(xml: &str) -> Option<DateTime<Utc>> {
    let marker = "timestamp=\"";
    let start = xml.find(marker)? + marker.len();
    let rest = &xml[start..];
    let end = rest.find('"')?;
    let secs: i64 = rest[..end].trim().parse().ok()?;
    DateTime::<Utc>::from_timestamp(secs, 0)
}

/// Parse `<station>` blocks; unit quirks: visibility is km (-> m), wind is
/// m/s (-> km/h), global radiation is W/m² (negative values are sensor faults).
fn parse_observations(xml: &str) -> (Option<DateTime<Utc>>, Vec<ObsStation>) {
    let mut stations = Vec::new();
    for block in crate::provider::xml::blocks(xml, "<station>", "</station>") {
        let Some(name) = crate::provider::xml::text(block, "name").filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        let (Some(lat), Some(lon)) = (parse_number(block, "latitude"), parse_number(block, "longitude")) else {
            continue;
        };
        if !(57.0..=60.0).contains(&lat) || !(21.0..=29.0).contains(&lon) {
            continue;
        }
        let visibility_m = parse_number(block, "visibility").map(|km| km * 1000.0);
        let global_radiation = parse_number(block, "globalradiation").filter(|v| *v >= 0.0);
        stations.push(ObsStation {
            name: name.trim().to_string(),
            lat,
            lon,
            temperature: parse_number(block, "airtemperature"),
            humidity: parse_number(block, "relativehumidity"),
            pressure: parse_number(block, "airpressure"),
            visibility_m,
            precipitation: parse_number(block, "precipitations"),
            wind_speed: parse_number(block, "windspeed").map(|v| v * 3.6),
            wind_direction: parse_number(block, "winddirection"),
            wind_gust: parse_number(block, "windspeedmax").map(|v| v * 3.6),
            phenomenon: crate::provider::xml::text(block, "phenomenon").unwrap_or_default(),
            uvindex: parse_number(block, "uvindex"),
            global_radiation,
        });
    }
    (observations_timestamp(xml), stations)
}

fn fetch_observations() -> ApiResult<(Option<DateTime<Utc>>, Vec<ObsStation>)> {
    let bytes = cached_get_bytes(OBS_URL, &[], BODY_LIMIT, OBS_TTL)?;
    let xml = String::from_utf8_lossy(&bytes);
    let parsed = parse_observations(&xml);
    if parsed.1.is_empty() {
        return Err("Ilmateenistus observations had no stations".to_string());
    }
    Ok(parsed)
}

/// Nearest station satisfying `keep`, capped at 150 km.
fn nearest_where<'a>(
    stations: &'a [ObsStation],
    lat: f64,
    lon: f64,
    keep: impl Fn(&ObsStation) -> bool,
) -> Option<(f64, &'a ObsStation)> {
    stations
        .iter()
        .filter(|s| keep(s))
        .map(|s| (crate::pollen::distance_km(lat, lon, s.lat, s.lon), s))
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .filter(|(d, _)| *d <= 150.0)
}

/// Synoptic weather stations measure temperature, pressure and wind; the
/// feed also lists river/coastal gauges that only report temperature.
fn complete_station(s: &ObsStation) -> bool {
    s.temperature.is_some() && s.pressure.is_some() && s.wind_speed.is_some()
}

fn condition_icon(phenomenon: &str, is_day: bool) -> (&'static str, &'static str) {
    let p = phenomenon.trim().to_ascii_lowercase();
    let clear = if is_day { "clear-day" } else { "clear-night" };
    let partly = if is_day { "partly-cloudy-day" } else { "partly-cloudy-night" };
    if p.contains("thunder") {
        ("thunderstorm", "thunderstorm")
    } else if p.contains("hail") {
        ("hail", "hail")
    } else if p.contains("sleet") {
        ("sleet", "sleet")
    } else if p.contains("snow") {
        ("snow", "snow")
    } else if p.contains("rain") || p.contains("drizzle") || p.contains("shower") {
        ("rain", "rain")
    } else if p.contains("fog") || p.contains("mist") || p.contains("haze") {
        ("fog", "fog")
    } else if p.contains("clear spells") || p.contains("partly") || p.contains("variable") {
        ("dry", partly)
    } else if p.contains("clear") || p.contains("sunny") {
        ("dry", clear)
    } else if p.contains("cloud") || p.contains("overcast") {
        ("dry", "cloudy")
    } else {
        ("dry", partly)
    }
}

fn local_timestamp(utc: DateTime<Utc>, lat: f64, lon: f64) -> String {
    crate::provider::to_local_dt(utc, ProviderId::Ilmateenistus, lat, lon).to_rfc3339()
}

fn current_condition(station: &ObsStation, is_day: bool, lon: f64) -> (Option<String>, Option<String>) {
    // Gauges without a phenomenon text fall back to an icon derived from
    // temperature, precipitation and visibility.
    if station.phenomenon.trim().is_empty() {
        crate::provider::current_icon_at(
            station.temperature,
            station.precipitation,
            station.visibility_m,
            None,
            lon,
            Some(is_day),
        )
    } else {
        let (condition, icon) = condition_icon(&station.phenomenon, is_day);
        (Some(condition.to_string()), Some(icon.to_string()))
    }
}

pub fn current_weather(lat: f64, lon: f64) -> ApiResult<CurrentResponse> {
    let (stamp, stations) = fetch_observations()?;
    // Prefer synoptic weather stations with pressure and wind; the feed also
    // lists river/coastal gauges that only measure temperature.
    let (dist_km, station) = nearest_where(&stations, lat, lon, complete_station)
        .or_else(|| nearest_where(&stations, lat, lon, |s| s.temperature.is_some()))
        .ok_or_else(|| "no Estonian station nearby".to_string())?;
    let utc = stamp.unwrap_or_else(Utc::now);
    let timestamp = local_timestamp(utc, lat, lon);
    let is_day = crate::provider::is_solar_day_ts(&timestamp, lon);
    let (condition, icon) = current_condition(station, is_day, lon);
    let precipitation_60 = station.precipitation;
    Ok(CurrentResponse {
        weather: CurrentWeather {
            timestamp,
            source_id: Some(1),
            icon,
            condition,
            temperature: station.temperature,
            dew_point: super::dew_point_c(station.temperature, station.humidity),
            relative_humidity: station.humidity,
            pressure_msl: station.pressure,
            visibility: station.visibility_m,
            cloud_cover: None,
            precipitation_60,
            sunshine_60: None,
            solar_60: station.global_radiation.map(|w| w / 1000.0),
            wind_speed_10: station.wind_speed,
            wind_direction_10: station.wind_direction,
            wind_gust_speed_10: station.wind_gust,
        },
        sources: vec![WeatherSource {
            id: 1,
            station_name: Some(station.name.clone()),
            height: None,
            distance: Some(dist_km * 1000.0),
        }],
        fallback: false,
    })
}

pub fn weather(lat: f64, lon: f64) -> ApiResult<WeatherResponse> {
    // Ilmateenistus publishes no machine-readable hourly series here.
    let mut resp = crate::provider::open_meteo::weather(lat, lon)?;
    resp.hourly_open_meteo = true;
    Ok(resp)
}

fn uv_report(
    station: &ObsStation,
    timestamp: String,
    lat: f64,
    lon: f64,
    utc: DateTime<Utc>,
) -> Option<OfficialUvReport> {
    // shortcut: observations only carry the current UV index at Pärnu and
    // Haapsalu, not a daily forecast; a positive reading stands in for the
    // official daily value until a daily peak feed exists.
    let today = station.uvindex?.round().clamp(0.0, 255.0) as u8;
    if today == 0 {
        return None;
    }
    let forecast_day = parse_ts(&timestamp)
        .map(|ts| ts.date_naive().to_string())
        .unwrap_or_else(|| crate::provider::local_date(lat, lon, utc).to_string());
    Some(OfficialUvReport {
        last_update: timestamp,
        forecast_day,
        station: station.name.clone(),
        today,
        tomorrow: None,
        dayafter: None,
    })
}

pub fn official_uv(lat: f64, lon: f64) -> ApiResult<Option<OfficialUvReport>> {
    let (stamp, stations) = fetch_observations()?;
    let Some((_, station)) = nearest_where(&stations, lat, lon, |s| s.uvindex.is_some()) else {
        return Ok(None);
    };
    let utc = stamp.unwrap_or_else(Utc::now);
    let timestamp = local_timestamp(utc, lat, lon);
    Ok(uv_report(station, timestamp, lat, lon, utc))
}

// ---- 4-day text report ----

/// Split the forecast XML into `(date, inner_xml)` pairs using the
/// `<forecast date="...">` wrapper; the inner text contains `<day>`/`<night>`.
fn forecast_blocks(xml: &str) -> Vec<(String, &str)> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(index) = rest.find("<forecast date=\"") {
        let after = &rest[index + "<forecast date=\"".len()..];
        let Some(quote) = after.find('"') else { break };
        let date = after[..quote].to_string();
        let Some(gt) = after[quote + 1..].find('>') else { break };
        let body = &after[quote + 1 + gt + 1..];
        let Some(end) = body.find("</forecast>") else { break };
        out.push((date, &body[..end]));
        rest = &body[end + "</forecast>".len()..];
    }
    out
}

fn parse_forecast_report(xml: &str) -> Option<DwdReport> {
    let mut forecasts = Vec::new();
    let mut headline = String::new();
    for (date, body) in forecast_blocks(xml) {
        for (tag, label) in [("night", "Night"), ("day", "Day")] {
            let Some(part) = crate::provider::xml::blocks(body, &format!("<{tag}>"), &format!("</{tag}>"))
                .into_iter()
                .next()
            else {
                continue;
            };
            let phenomenon = crate::provider::xml::text(part, "phenomenon").unwrap_or_default();
            let text = crate::provider::xml::text(part, "text").unwrap_or_default();
            if phenomenon.trim().is_empty() && text.trim().is_empty() {
                continue;
            }
            if headline.is_empty() && !phenomenon.trim().is_empty() {
                headline = format!("Forecast for Estonia: {}", phenomenon.trim());
            }
            let tmin = crate::provider::xml::f64(part, "tempmin");
            let tmax = crate::provider::xml::f64(part, "tempmax");
            let mut content = String::new();
            if !phenomenon.trim().is_empty() {
                content.push_str(phenomenon.trim());
            }
            if let (Some(lo), Some(hi)) = (tmin, tmax) {
                if !content.is_empty() {
                    content.push_str(" · ");
                }
                content.push_str(&format!("{lo}…{hi} °C"));
            }
            if !text.trim().is_empty() {
                if !content.is_empty() {
                    content.push_str("\n\n");
                }
                content.push_str(text.trim());
            }
            forecasts.push(ReportForecast {
                title: format!("{date} – {label}"),
                text: content,
            });
        }
    }
    if forecasts.is_empty() {
        return None;
    }
    if headline.is_empty() {
        headline = "Forecast for Estonia".to_string();
    }
    Some(DwdReport {
        region: "EE".to_string(),
        area_name: "Estonia".to_string(),
        office: "Estonian Environment Agency".to_string(),
        issued: String::new(),
        headline,
        synoptic: String::new(),
        warn_short: String::new(),
        warn_medium: String::new(),
        forecasts,
    })
}

pub fn report(_lat: f64, _lon: f64) -> ApiResult<Option<DwdReport>> {
    let bytes = cached_get_bytes(
        FORECAST_URL,
        &[("lang", "eng".to_string())],
        BODY_LIMIT,
        StdDuration::from_secs(900),
    )?;
    let xml = String::from_utf8_lossy(&bytes);
    Ok(parse_forecast_report(&xml))
}

// ---- warnings: MeteoAlarm polygons + county warning feed ----

const COUNTIES: [(&str, f64, f64); 15] = [
    ("harju", 59.437, 24.754),
    ("hiiu", 58.999, 22.747),
    ("ida-viru", 59.377, 27.413),
    ("jogeva", 58.746, 26.395),
    ("jarva", 58.886, 25.557),
    ("laane", 58.944, 23.541),
    ("laane-viru", 59.351, 26.361),
    ("polva", 58.060, 27.070),
    ("parnu", 58.386, 24.497),
    ("rapla", 59.007, 24.793),
    ("saare", 58.248, 22.504),
    ("tartu", 58.378, 26.729),
    ("valga", 57.778, 26.047),
    ("viljandi", 58.364, 25.590),
    ("voru", 57.846, 27.019),
];

fn ascii_fold(s: &str) -> String {
    s.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'õ' | 'ö' => 'o',
            'ä' => 'a',
            'ü' => 'u',
            'š' => 's',
            'ž' => 'z',
            other => other,
        })
        .collect()
}

/// Normalise `"Jõgeva maakond"` / `"Jogeva county"` to `"jogeva"` so county
/// names in the feed match the hardcoded `COUNTIES` keys.
fn county_key(raw: &str) -> String {
    let lower = ascii_fold(raw.trim());
    let trimmed = lower
        .strip_suffix(" maakond")
        .or_else(|| lower.strip_suffix(" county"))
        .unwrap_or(&lower)
        .trim();
    trimmed.to_string()
}

fn nearest_county(lat: f64, lon: f64) -> &'static str {
    COUNTIES
        .iter()
        .min_by(|a, b| {
            crate::pollen::distance_km(lat, lon, a.1, a.2)
                .total_cmp(&crate::pollen::distance_km(lat, lon, b.1, b.2))
        })
        .map(|(name, _, _)| *name)
        .unwrap_or("harju")
}

/// The warning feed lists multiple counties per row separated by `,` or `;`;
/// check either the Estonian or English area string.
fn area_matches(area_est: &str, area_eng: &str, county: &str) -> bool {
    [area_est, area_eng].into_iter().any(|area| {
        area.split([',', ';']).any(|part| {
            let key = county_key(part);
            !key.is_empty() && key == county
        })
    })
}

fn local_wall_time(date: NaiveDate, time: NaiveTime, lat: f64, lon: f64) -> Option<DateTime<FixedOffset>> {
    let offset = crate::provider::local_date_offset(
        ProviderId::Ilmateenistus,
        lat,
        lon,
        &date.to_string(),
    );
    offset.from_local_datetime(&date.and_time(time)).single()
}

/// Warning text is free-form: the phenomenon is everything before the first
/// `YYYY-MM-DD HH:MM` pair, and the first two timestamps are onset and
/// expiry (expiry may be absent).
fn parse_content(
    content: &str,
    lat: f64,
    lon: f64,
) -> (String, Option<DateTime<FixedOffset>>, Option<DateTime<FixedOffset>>) {
    // Scan whitespace tokens so date/time pairs split by punctuation still parse.
    let tokens: Vec<&str> = content.split_whitespace().collect();
    let mut times = Vec::new();
    let mut first_time_token = None;
    let mut i = 0;
    while i + 1 < tokens.len() {
        let date_tok = tokens[i].trim_end_matches(['.', ',']);
        let time_tok = tokens[i + 1].trim_end_matches(['.', ',']);
        if let (Ok(date), Ok(time)) = (
            NaiveDate::parse_from_str(date_tok, "%Y-%m-%d"),
            NaiveTime::parse_from_str(time_tok, "%H:%M"),
        ) {
            if first_time_token.is_none() {
                first_time_token = Some(i);
            }
            if let Some(dt) = local_wall_time(date, time, lat, lon) {
                times.push(dt);
            }
            i += 2;
            continue;
        }
        i += 1;
    }
    let phenomenon = first_time_token
        .map(|end| tokens[..end].join(" "))
        .unwrap_or_default()
        .trim_matches(|c: char| c.is_whitespace() || c == '.' || c == ',' || c == '-' || c == ':')
        .to_string();
    (phenomenon, times.first().copied(), times.get(1).copied())
}

/// Heuristic severity: the county feed has no numeric scale, only text.
fn severity_for(phenomenon: &str) -> &'static str {
    let p = ascii_fold(phenomenon);
    if p.contains("thunder") || p.contains("storm") || p.contains("heavy rain") || p.contains("flood") {
        "severe"
    } else {
        "moderate"
    }
}

/// Map English/Estonian warning text to coarse hazard categories for
/// deduplicating `hoiatus.php` rows against MeteoAlarm alerts.
fn hazard_categories(text: &str) -> Vec<&'static str> {
    let lower = ascii_fold(text);
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_alphabetic())
        .filter(|w| !w.is_empty())
        .collect();
    let has = |stems: &[&str]| words.iter().any(|word| stems.iter().any(|stem| word.starts_with(stem)));
    let mut out = Vec::new();
    let mut add = |category: &'static str, stems: &[&str]| {
        if has(stems) && !out.contains(&category) {
            out.push(category);
        }
    };
    add("fog", &["fog", "mist", "udu"]);
    add("wind", &["wind", "gust", "tuul"]);
    add("rain", &["rain", "shower", "vihm"]);
    add("snow_ice", &["snow", "sleet", "ice", "icy", "icing", "slippery", "lumi", "lobjakas", "jaa", "libed"]);
    add("thunder", &["thunder", "lightning", "aike", "storm", "torm"]);
    add("heat", &["heat", "kuum"]);
    add("cold", &["cold", "kulm"]);
    add("flood", &["flood", "uleujutus"]);
    out
}

fn parse_hoiatus(xml: &str) -> Vec<(i64, String, String, String, String)> {
    let mut out = Vec::new();
    for block in crate::provider::xml::blocks(xml, "<warning>", "</warning>") {
        let timestamp = crate::provider::xml::text(block, "timestamp")
            .and_then(|s| s.trim().parse::<i64>().ok())
            .unwrap_or(0);
        let area_est = crate::provider::xml::text(block, "area_est").unwrap_or_default();
        let area_eng = crate::provider::xml::text(block, "area_eng").unwrap_or_default();
        let content_est = crate::provider::xml::text(block, "content_est").unwrap_or_default();
        let content_eng = crate::provider::xml::text(block, "content_eng").unwrap_or_default();
        if content_est.trim().is_empty() && content_eng.trim().is_empty() {
            continue;
        }
        out.push((timestamp, area_est, area_eng, content_est, content_eng));
    }
    out
}

fn alert_text(alert: &Alert) -> String {
    [
        alert.event_en.as_deref(),
        alert.headline_en.as_deref(),
        alert.description_en.as_deref(),
        alert.event_de.as_deref(),
        alert.headline_de.as_deref(),
        alert.description_de.as_deref(),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" ")
}

/// Time span used for duplicate detection; alerts without expiry are treated
/// as lasting 7 days so they still overlap matching warnings.
fn window(alert: &Alert) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
    let start = parse_ts(&alert.onset)?.with_timezone(&Utc);
    let end = alert
        .expires
        .as_deref()
        .and_then(parse_ts)
        .map(|t| t.with_timezone(&Utc))
        .unwrap_or(start + Duration::days(7));
    Some((start, end))
}

fn alerts_overlap(a: &Alert, b: &Alert) -> bool {
    let (Some((a0, a1)), Some((b0, b1))) = (window(a), window(b)) else {
        return false;
    };
    a0 < b1 && b0 < a1
}

fn parse_hoiatus_alerts(
    xml: &str,
    lat: f64,
    lon: f64,
    now: DateTime<Utc>,
) -> Vec<Alert> {
    let county = nearest_county(lat, lon);
    let mut alerts = Vec::new();
    for (timestamp, area_est, area_eng, content_est, content_eng) in parse_hoiatus(xml) {
        if !area_matches(&area_est, &area_eng, county) {
            continue;
        }
        let content = if content_eng.trim().is_empty() {
            content_est.as_str()
        } else {
            content_eng.as_str()
        };
        let (phenomenon, onset, expires) = parse_content(content, lat, lon);
        let Some(onset) = onset else { continue };
        if expires.is_some_and(|end| end.with_timezone(&Utc) <= now) {
            continue;
        }
        let area = if area_eng.trim().is_empty() {
            area_est.trim().to_string()
        } else {
            area_eng.trim().to_string()
        };
        let event = if phenomenon.is_empty() {
            "Weather warning".to_string()
        } else {
            phenomenon.clone()
        };
        let headline = format!(
            "{} warning for {}",
            event,
            if area.is_empty() { "Estonia" } else { area.as_str() }
        );
        let external_id = format!(
            "ilmateenistus-{}-{}-{}",
            area_est.trim(),
            timestamp,
            phenomenon
        );
        alerts.push(Alert {
            id: crate::provider::fnv1a_id(&external_id),
            severity: Some(severity_for(&event).to_string()),
            onset: onset.to_rfc3339(),
            expires: expires.map(|e| e.to_rfc3339()),
            event_de: None,
            event_en: Some(event),
            headline_de: None,
            headline_en: Some(headline),
            description_de: None,
            description_en: Some(content.trim().to_string()),
            instruction_de: None,
            instruction_en: None,
            source: AlertSource::Dwd,
            is_civil: Some(false),
            alert_source_label: Some("Ilmateenistus".to_string()),
            external_id: Some(external_id),
            area_desc: (!area.is_empty()).then_some(area),
            sender_name: Some("Estonian Environment Agency".to_string()),
            url: None,
            is_cancel: false,
        });
    }
    alerts
}

/// Append county alerts that are not already covered by a MeteoAlarm alert
/// (same overlapping window plus matching hazard category, or event-name
/// containment when categories are unknown).
fn merge_hoiatus(
    alerts: &mut Vec<Alert>,
    meteoalarm_count: usize,
    xml: &str,
    lat: f64,
    lon: f64,
    now: DateTime<Utc>,
) {
    let existing_count = meteoalarm_count.min(alerts.len());
    for alert in parse_hoiatus_alerts(xml, lat, lon, now) {
        let categories = hazard_categories(&alert_text(&alert));
        let duplicate = alerts[..existing_count].iter().any(|existing| {
            if !alerts_overlap(existing, &alert) {
                return false;
            }
            let existing_categories = hazard_categories(&alert_text(existing));
            if !categories.is_empty() && !existing_categories.is_empty() {
                categories.iter().any(|c| existing_categories.contains(c))
            } else {
                let event = alert.event_en.as_deref().unwrap_or("").to_ascii_lowercase();
                !event.is_empty() && alert_text(existing).to_ascii_lowercase().contains(&event)
            }
        });
        if !duplicate {
            alerts.push(alert);
        }
    }
}

/// Combine MeteoAlarm polygons with county alerts. Either source alone is
/// enough to answer; only when both fail is an error returned.
pub fn alerts(lat: f64, lon: f64) -> ApiResult<AlertsResponse> {
    let mut meteo_err = None;
    let mut resp = match super::meteoalarm::alerts(lat, lon) {
        Ok(resp) => resp,
        Err(error) => {
            meteo_err = Some(error);
            AlertsResponse { alerts: Vec::new(), location: None, civil_failed: false }
        }
    };
    let meteoalarm_count = resp.alerts.len();
    match cached_get_bytes(
        WARN_URL,
        &[("lang", "eng".to_string())],
        BODY_LIMIT,
        StdDuration::from_secs(300),
    ) {
        Ok(bytes) => {
            let xml = String::from_utf8_lossy(&bytes);
            merge_hoiatus(&mut resp.alerts, meteoalarm_count, &xml, lat, lon, Utc::now());
            if let Some(meteo) = meteo_err {
                if resp.alerts.is_empty() {
                    return Err(format!("{meteo}; hoiatus had no warnings"));
                }
            }
        }
        Err(error) => {
            if let Some(meteo) = meteo_err {
                return Err(format!("{meteo}; hoiatus: {error}"));
            }
        }
    }
    Ok(resp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_observations_and_filters_missing_temperature() {
        let xml = include_str!("../../../../tests/fixtures/ilmateenistus_obs.xml");
        let (stamp, stations) = parse_observations(xml);
        assert!(stamp.is_some());
        assert_eq!(stations.len(), 11);
        let tallinn = stations.iter().find(|s| s.name == "Tallinn-Harku").unwrap();
        assert_eq!(tallinn.temperature, Some(3.1));
        assert_eq!(tallinn.humidity, Some(90.9));
        assert_eq!(tallinn.pressure, Some(1014.8));
        assert_eq!(tallinn.wind_speed, Some(3.0 * 3.6));
        assert_eq!(tallinn.wind_gust, Some(4.0 * 3.6));
        assert_eq!(tallinn.wind_direction, Some(243.0));
        assert_eq!(tallinn.visibility_m, Some(35_000.0));
        assert_eq!(tallinn.phenomenon, "Overcast");
        let old = stations.iter().find(|s| s.name == "Naissaare").unwrap();
        assert_eq!(old.temperature, None);
    }

    #[test]
    fn current_prefers_complete_stations_and_falls_back_to_condition_icon() {
        let xml = include_str!("../../../../tests/fixtures/ilmateenistus_obs.xml");
        let (stamp, stations) = parse_observations(xml);
        // Tallinn center is closest to Tallinn-Harku (not the temperature-less Naissaare).
        let (dist, station) = nearest_where(&stations, 59.437, 24.754, complete_station).unwrap();
        assert!(dist < 20.0, "{dist}");
        assert_eq!(station.name, "Tallinn-Harku");
        // Kuressaare linn only measures temperature; the synoptic station
        // Roomassaare is chosen instead.
        let (dist, station) = nearest_where(&stations, 58.248, 22.504, complete_station).unwrap();
        assert!(dist < 10.0, "{dist}");
        assert_eq!(station.name, "Roomassaare");
        let temp_only = stations.iter().find(|s| s.name == "Kuressaare linn").unwrap();
        assert!(!complete_station(temp_only));
        let (condition, icon) = current_condition(temp_only, true, 22.49);
        assert_eq!(condition.as_deref(), Some("dry"));
        assert_eq!(icon.as_deref(), Some("partly-cloudy-day"));
        let (condition, icon) = current_condition(temp_only, false, 22.49);
        assert_eq!(condition.as_deref(), Some("dry"));
        assert_eq!(icon.as_deref(), Some("partly-cloudy-night"));
        let mut rainy = temp_only.clone();
        rainy.precipitation = Some(2.0);
        let (condition, icon) = current_condition(&rainy, true, 22.49);
        assert_eq!(condition.as_deref(), Some("rain"));
        assert_eq!(icon.as_deref(), Some("rain"));
        let timestamp = local_timestamp(stamp.unwrap(), 59.437, 24.754);
        assert!(timestamp.ends_with("+02:00"), "{timestamp}");
        assert_eq!(condition_icon("Moderate rain", true), ("rain", "rain"));
        assert_eq!(condition_icon("Cloudy with some clear spells", true), ("dry", "partly-cloudy-day"));
        assert_eq!(condition_icon("Fog", false), ("fog", "fog"));
        assert_eq!(condition_icon("Light sleet", true), ("sleet", "sleet"));
    }

    #[test]
    fn official_uv_ignores_zero_live_values() {
        let xml = include_str!("../../../../tests/fixtures/ilmateenistus_obs.xml");
        let (stamp, stations) = parse_observations(xml);
        let parnu = stations.iter().find(|s| s.name == "Pärnu").unwrap();
        assert_eq!(parnu.uvindex, Some(0.0));
        let timestamp = local_timestamp(stamp.unwrap(), 59.437, 24.754);
        let utc = stamp.unwrap();
        assert!(uv_report(parnu, timestamp.clone(), 59.437, 24.754, utc).is_none());
        let mut low = parnu.clone();
        low.uvindex = Some(0.3);
        assert!(uv_report(&low, timestamp.clone(), 59.437, 24.754, utc).is_none());
        let mut sunny = parnu.clone();
        sunny.uvindex = Some(5.4);
        let report = uv_report(&sunny, timestamp, 59.437, 24.754, utc).expect("positive UV report");
        assert_eq!(report.today, 5);
        assert_eq!(report.station, "Pärnu");
        assert!(report.forecast_day.starts_with("2026-12-18"));
    }

    #[test]
    fn folds_uppercase_estonian_letters_and_matches_words() {
        assert_eq!(ascii_fold("Äike"), "aike");
        assert_eq!(ascii_fold("Üleujutus"), "uleujutus");
        assert_eq!(county_key("Jõgeva maakond"), "jogeva");
        assert!(hazard_categories("Äike. 2026-12-18 04:00").contains(&"thunder"));
        assert!(hazard_categories("Üleujutus").contains(&"flood"));
        assert!(!hazard_categories("road surface is wet").contains(&"snow_ice"));
        assert!(hazard_categories("Road is icy").contains(&"snow_ice"));
    }

    #[test]
    fn parses_forecast_report_days_and_parts() {
        let xml = include_str!("../../../../tests/fixtures/ilmateenistus_forecast.xml");
        let report = parse_forecast_report(xml).unwrap();
        assert_eq!(report.office, "Estonian Environment Agency");
        assert_eq!(report.area_name, "Estonia");
        assert_eq!(report.forecasts.len(), 8);
        assert_eq!(report.forecasts[0].title, "2026-12-18 – Night");
        assert!(report.forecasts[0].text.contains("Moderate rain"));
        assert!(!report.headline.is_empty());
    }

    #[test]
    fn parses_and_dedupes_hoiatus_warnings() {
        let xml = include_str!("../../../../tests/fixtures/ilmateenistus_warnings.xml");
        let now = parse_ts("2026-12-18T02:00:00Z").unwrap().with_timezone(&Utc);
        let harju = parse_hoiatus_alerts(xml, 59.437, 24.754, now);
        assert_eq!(harju.len(), 1);
        assert!(harju[0].event_en.as_deref().unwrap_or("").contains("Fog"));
        assert!(harju[0].area_desc.as_deref().unwrap_or("").contains("Harju"));
        assert!(harju[0].onset.ends_with("+02:00"), "{}", harju[0].onset);
        assert!(harju[0].expires.is_some());
        // Ida-Viru warning is not shown in Tallinn/Harju.
        let narva = parse_hoiatus_alerts(xml, 59.377, 28.190, now);
        assert_eq!(narva.len(), 1);
        assert!(narva[0].area_desc.as_deref().unwrap_or("").contains("Ida-Viru"));
        // Expired amendments are dropped.
        let later = parse_ts("2026-12-18T20:00:00Z").unwrap().with_timezone(&Utc);
        assert!(parse_hoiatus_alerts(xml, 59.437, 24.754, later).is_empty());

        // A matching MeteoAlarm fog warning suppresses the duplicate hoiatus row.
        let mut alerts = vec![Alert {
            id: 1,
            severity: Some("moderate".into()),
            onset: "2026-12-18T04:00:00+02:00".into(),
            expires: Some("2026-12-18T16:00:00+02:00".into()),
            event_de: None,
            event_en: Some("Fog Level 1".into()),
            headline_de: None,
            headline_en: Some("Yellow Fog Warning issued for Estonia - Harju".into()),
            description_de: None,
            description_en: None,
            instruction_de: None,
            instruction_en: None,
            source: AlertSource::Dwd,
            is_civil: Some(false),
            alert_source_label: Some("MeteoAlarm".into()),
            external_id: Some("meteoalarm-test".into()),
            area_desc: Some("Harju".into()),
            sender_name: None,
            url: None,
            is_cancel: false,
        }];
        merge_hoiatus(&mut alerts, 1, xml, 59.437, 24.754, now);
        assert_eq!(alerts.len(), 1, "duplicate fog warning must be merged");
        // A wind warning is distinct and stays.
        let mut wind = alerts.clone();
        wind[0].event_en = Some("Wind Level 1".into());
        wind[0].headline_en = Some("Yellow Wind Warning issued for Estonia - Harju".into());
        merge_hoiatus(&mut wind, 1, xml, 59.437, 24.754, now);
        assert_eq!(wind.len(), 2);
    }

    #[test]
    #[ignore = "network: live Ilmateenistus, Open-Meteo and MeteoAlarm endpoints"]
    fn live_observations_forecast_report_uv_and_alerts() {
        let current = current_weather(59.437, 24.754).expect("live current");
        assert!(current.weather.temperature.is_some());
        let forecast = weather(59.437, 24.754).expect("live forecast");
        assert!(forecast.hourly_open_meteo && !forecast.weather.is_empty());
        let rep = report(59.437, 24.754).expect("live report");
        assert!(rep.is_some_and(|r| !r.forecasts.is_empty()));
        let _ = official_uv(59.437, 24.754).expect("live uv");
        let _ = crate::provider::alerts(59.437, 24.754, "Europe/Tallinn").expect("live alerts");
        let _ = crate::provider::warning_map(59.437, 24.754, Utc::now()).expect("live map");
    }
}
