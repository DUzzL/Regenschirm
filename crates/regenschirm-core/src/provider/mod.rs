//! Weather-provider routing: which national service (or the Open-Meteo
//! fallback) serves a location, and which Regenschirm features it can
//! honestly provide there. Frontends gate fetches and UI on
//! `Capabilities` instead of guessing from missing data.

pub mod dmi;
pub mod dwd;
pub mod eccc;
pub mod fmi;
pub mod geo;
pub mod geo_data;
pub mod geosphere;
pub mod metno;
pub mod nws;
pub mod open_meteo;
pub mod smhi;

pub use crate::api::reset_brightsky_backoff;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProviderId {
    Dwd,
    GeoSphere,
    Smhi,
    Nws,
    Eccc,
    MetNo,
    Dmi,
    Fmi,
    OpenMeteo,
}

impl ProviderId {
    pub fn as_key(self) -> &'static str {
        match self {
            Self::Dwd => "dwd",
            Self::GeoSphere => "geosphere",
            Self::Smhi => "smhi",
            Self::Nws => "nws",
            Self::Eccc => "eccc",
            Self::MetNo => "metno",
            Self::Dmi => "dmi",
            Self::Fmi => "fmi",
            Self::OpenMeteo => "openmeteo",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Dwd => "Deutscher Wetterdienst (DWD)",
            Self::GeoSphere => "GeoSphere Austria",
            Self::Smhi => "SMHI",
            Self::Nws => "National Weather Service (NOAA)",
            Self::Eccc => "Environment and Climate Change Canada",
            Self::MetNo => "MET Norway",
            Self::Dmi => "Danish Meteorological Institute (DMI)",
            Self::Fmi => "Finnish Meteorological Institute (FMI)",
            Self::OpenMeteo => "Open-Meteo",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capabilities {
    pub station: bool,
    pub forecast_days: u8,
    pub radar: bool,
    pub rain_nowcast: bool,
    pub warnings: bool,
    pub warning_map: bool,
    pub civil_alerts: bool,
    pub storms: bool,
    pub history: bool,
    pub report: bool,
    pub pollen: bool,
    pub biowetter: bool,
    pub fire_danger: bool,
}

impl Default for Capabilities {
    fn default() -> Self {
        Self {
            station: false,
            forecast_days: 0,
            radar: false,
            rain_nowcast: false,
            warnings: false,
            warning_map: false,
            civil_alerts: false,
            storms: false,
            history: false,
            report: false,
            pollen: false,
            biowetter: false,
            fire_danger: false,
        }
    }
}

pub fn resolve(lat: f64, lon: f64) -> ProviderId {
    geo::resolve(lat, lon)
}

pub fn capabilities_for(lat: f64, lon: f64) -> Capabilities {
    capabilities(resolve(lat, lon))
}

pub fn capabilities(id: ProviderId) -> Capabilities {
    match id {
        ProviderId::Dwd => Capabilities {
            station: true, forecast_days: 10, radar: true,
            rain_nowcast: true, warnings: true,
            warning_map: true, civil_alerts: true, storms: true,
            history: true, report: true, pollen: true, biowetter: true,
            fire_danger: true,
        },
        ProviderId::OpenMeteo => Capabilities {
            station: false, forecast_days: 10, radar: false,
            rain_nowcast: false, warnings: false,
            warning_map: false, civil_alerts: false, storms: false,
            history: true, report: false, pollen: false, biowetter: false,
            fire_danger: false,
        },
        ProviderId::GeoSphere => Capabilities {
            station: true, forecast_days: 3, radar: false,
            rain_nowcast: true, warnings: true,
            warning_map: true, civil_alerts: false, storms: false,
            history: true, report: false, pollen: false, biowetter: false,
            fire_danger: false,
        },
        ProviderId::Smhi => Capabilities {
            station: true, forecast_days: 10, radar: true,
            rain_nowcast: false, warnings: true,
            warning_map: true, civil_alerts: true, storms: false,
            history: false, report: false, pollen: false, biowetter: false,
            fire_danger: true,
        },
        ProviderId::Nws => Capabilities {
            station: true, forecast_days: 7, radar: true,
            rain_nowcast: false, warnings: true,
            warning_map: true, civil_alerts: true, storms: false,
            history: true, report: true, pollen: false, biowetter: false,
            fire_danger: false,
        },
        ProviderId::Eccc => Capabilities {
            station: true, forecast_days: 7, radar: true,
            rain_nowcast: false, warnings: true,
            warning_map: true, civil_alerts: false, storms: false,
            history: true, report: true, pollen: false, biowetter: false,
            fire_danger: false,
        },
        ProviderId::MetNo => Capabilities {
            station: false, forecast_days: 9, radar: false,
            rain_nowcast: true, warnings: true,
            warning_map: true, civil_alerts: false, storms: false,
            history: false, report: false, pollen: false, biowetter: false,
            fire_danger: false,
        },
        ProviderId::Dmi => Capabilities {
            station: true, forecast_days: 3, radar: false,
            rain_nowcast: false, warnings: false,
            warning_map: false, civil_alerts: false, storms: true,
            history: true, report: false, pollen: false, biowetter: false,
            fire_danger: false,
        },
        ProviderId::Fmi => Capabilities {
            station: true, forecast_days: 10, radar: false,
            rain_nowcast: false, warnings: true,
            warning_map: true, civil_alerts: false, storms: true,
            history: true, report: false, pollen: false, biowetter: false,
            fire_danger: false,
        },
    }
}

/// Mandatory licence attributions for a provider (CC BY where required).
pub fn attribution(id: ProviderId) -> Vec<(&'static str, &'static str)> {
    match id {
        ProviderId::Dwd => vec![
            ("Deutscher Wetterdienst (DWD) via Bright Sky", "https://brightsky.dev"),
            ("BBK / NINA (warnung.bund.de)", "https://warnung.bund.de"),
        ],
        ProviderId::OpenMeteo => vec![("Open-Meteo (CC BY 4.0)", "https://open-meteo.com")],
        ProviderId::GeoSphere => vec![("GeoSphere Austria (CC BY 4.0)", "https://data.hub.geosphere.at")],
        ProviderId::Smhi => vec![("SMHI (CC BY 4.0)", "https://opendata.smhi.se")],
        ProviderId::Nws => vec![("NOAA / National Weather Service", "https://api.weather.gov")],
        ProviderId::Eccc => vec![("Environment and Climate Change Canada", "https://api.weather.gc.ca")],
        ProviderId::MetNo => vec![("MET Norway (CC BY 4.0)", "https://api.met.no")],
        ProviderId::Dmi => vec![("DMI (CC BY 4.0)", "https://opendataapi.dmi.dk")],
        ProviderId::Fmi => vec![("FMI (CC BY 4.0)", "https://opendata.fmi.fi")],
    }
}

/// Optional data sources that are actually loaded for the current place.
/// Frontends fill this from their live state so the attribution list never
/// names a source that was not used (e.g. Open-Meteo on a pure NWS place).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UsedSources {
    pub air: bool,
    pub pressure: bool,
    pub sun: bool,
    pub alerts: bool,
    pub civil_failed: bool,
    pub nominatim: bool,
    pub ip_location: bool,
    /// Current weather or forecast came from Open-Meteo because the national
    /// provider failed.
    pub fallback: bool,
}

fn open_meteo_attribution(with_cams: bool) -> (&'static str, &'static str) {
    if with_cams {
        ("Open-Meteo / CAMS (CC BY 4.0)", "https://open-meteo.com")
    } else {
        ("Open-Meteo (CC BY 4.0)", "https://open-meteo.com")
    }
}

/// Attribution list for the currently shown place. `None` means no location
/// yet, which yields an empty list instead of a misleading DWD default.
pub fn active_attribution(
    id: Option<ProviderId>,
    used: UsedSources,
) -> Vec<(&'static str, &'static str)> {
    let Some(id) = id else { return Vec::new() };
    let caps = capabilities(id);
    let mut out = Vec::new();
    match id {
        ProviderId::Dwd => {
            out.push(("Deutscher Wetterdienst (DWD) via Bright Sky", "https://brightsky.dev"));
            // UV, pollen, bioweather, forest-fire danger and the text report
            // all come from DWD Open Data; storm cells and warning polygons
            // from the DWD GeoServer.
            out.push(("DWD Open Data", "https://opendata.dwd.de"));
            out.push(("DWD GeoServer", "https://maps.dwd.de"));
            if used.alerts && !used.civil_failed {
                out.push(("BBK / NINA (warnung.bund.de)", "https://warnung.bund.de"));
            }
        }
        ProviderId::Smhi => {
            out.push(("SMHI (CC BY 4.0)", "https://opendata.smhi.se"));
            if used.alerts && !used.civil_failed {
                out.push(("Sveriges Radio / Krisinformation (VMA)", "https://vmaapi.sr.se"));
            }
        }
        ProviderId::OpenMeteo => out.push(open_meteo_attribution(used.air)),
        other => out.extend(attribution(other)),
    }
    if id != ProviderId::OpenMeteo && (used.air || used.pressure || used.fallback) {
        out.push(open_meteo_attribution(used.air));
    }
    if used.sun {
        out.push(("sunrise-sunset.org", "https://sunrise-sunset.org"));
    }
    if caps.radar {
        out.push(("OpenFreeMap", "https://openfreemap.org"));
        out.push(("© OpenMapTiles", "https://openmaptiles.org"));
        out.push(("Data from OpenStreetMap", "https://www.openstreetmap.org/copyright"));
    }
    if used.nominatim {
        out.push((
            "OpenStreetMap contributors (Nominatim)",
            "https://www.openstreetmap.org/copyright",
        ));
    }
    if used.ip_location {
        out.push(("ipwho.is", "https://ipwho.is"));
    }
    out
}

pub(crate) fn fnv1a_id(s: &str) -> i64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    (h & 0x7fff_ffff_ffff_ffff) as i64
}

// ---- local wall clocks for providers that deliver UTC timestamps ----
//
// DWD and Open-Meteo attach the location's offset themselves; the national
// services below send UTC, so the UI would show UTC and group daily rows by
// the wrong calendar date. The switches are computed without a tz database.

fn last_weekday_of_month(year: i32, month: u32, weekday: Weekday) -> NaiveDate {
    let first_next = if month == 12 {
        NaiveDate::from_ymd_opt(year + 1, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(year, month + 1, 1)
    }
    .expect("valid month");
    let mut day = first_next.pred_opt().expect("valid date");
    while day.weekday() != weekday {
        day = day.pred_opt().expect("weekday in month");
    }
    day
}

fn nth_weekday_of_month(year: i32, month: u32, weekday: Weekday, n: u32) -> NaiveDate {
    let first = NaiveDate::from_ymd_opt(year, month, 1).expect("valid month");
    let offset = (weekday.num_days_from_monday() as i64
        - first.weekday().num_days_from_monday() as i64)
        .rem_euclid(7);
    first + Duration::days(offset + (n as i64 - 1) * 7)
}

fn is_eu_dst(utc: DateTime<Utc>) -> bool {
    let year = utc.year();
    let start = last_weekday_of_month(year, 3, Weekday::Sun)
        .and_hms_opt(1, 0, 0).expect("01:00")
        .and_utc();
    let end = last_weekday_of_month(year, 10, Weekday::Sun)
        .and_hms_opt(1, 0, 0).expect("01:00")
        .and_utc();
    utc >= start && utc < end
}

fn is_na_dst(utc: DateTime<Utc>, std_minutes: i32) -> bool {
    let year = utc.year();
    let start = nth_weekday_of_month(year, 3, Weekday::Sun, 2)
        .and_hms_opt(2, 0, 0).expect("02:00")
        - Duration::minutes(std_minutes as i64);
    let end = nth_weekday_of_month(year, 11, Weekday::Sun, 1)
        .and_hms_opt(1, 0, 0).expect("01:00")
        - Duration::minutes(std_minutes as i64);
    utc >= start.and_utc() && utc < end.and_utc()
}

fn zone_minutes(base_minutes: i32, dst: bool) -> FixedOffset {
    FixedOffset::east_opt((base_minutes + if dst { 60 } else { 0 }) * 60)
        .unwrap_or_else(|| FixedOffset::east_opt(0).expect("UTC"))
}

/// Wall-clock offset for one provider at one instant.
///
/// shortcut: Canadian/US zones are approximated by longitude bands (e.g.
/// Saskatchewan has no DST, Arizona switches later); upgrade to tz data if
/// exact provincial borders ever matter.
pub(crate) fn local_offset(id: ProviderId, _lat: f64, lon: f64, utc: DateTime<Utc>) -> FixedOffset {
    match id {
        // Both already carry the location's offset in their timestamps.
        ProviderId::Dwd | ProviderId::OpenMeteo => {
            FixedOffset::east_opt(0).expect("UTC")
        }
        ProviderId::GeoSphere | ProviderId::Smhi | ProviderId::MetNo => {
            zone_minutes(60, is_eu_dst(utc))
        }
        // shortcut: Greenland (Nuuk) stays at UTC-2 all year; east/north
        // Greenland uses other zones. upgrade to tz data if needed.
        ProviderId::Dmi if lon <= -10.0 => zone_minutes(-120, false),
        ProviderId::Dmi => zone_minutes(60, is_eu_dst(utc)),
        ProviderId::Fmi => zone_minutes(120, is_eu_dst(utc)),
        ProviderId::Eccc => {
            if lon > -60.0 {
                // Newfoundland: UTC-3:30, DST UTC-2:30.
                zone_minutes(-210, is_na_dst(utc, -210))
            } else if lon > -68.0 {
                zone_minutes(-240, is_na_dst(utc, -240))
            } else if lon > -88.0 {
                zone_minutes(-300, is_na_dst(utc, -300))
            } else if lon > -102.0 {
                zone_minutes(-360, is_na_dst(utc, -360))
            } else if lon > -115.0 {
                zone_minutes(-420, is_na_dst(utc, -420))
            } else {
                zone_minutes(-480, is_na_dst(utc, -480))
            }
        }
        ProviderId::Nws => {
            if _lat < 20.0 && lon > -70.0 {
                zone_minutes(-240, false) // Puerto Rico / USVI
            } else if _lat < 24.0 && lon < -150.0 {
                zone_minutes(-600, false) // Hawaii
            } else if _lat > 51.0 && lon < -130.0 {
                zone_minutes(-540, is_na_dst(utc, -540)) // Alaska
            } else if lon > -85.0 {
                zone_minutes(-300, is_na_dst(utc, -300))
            } else if lon > -102.0 {
                zone_minutes(-360, is_na_dst(utc, -360))
            } else if lon > -115.0 {
                zone_minutes(-420, is_na_dst(utc, -420))
            } else {
                zone_minutes(-480, is_na_dst(utc, -480))
            }
        }
    }
}

pub(crate) fn to_local_dt(
    dt: DateTime<Utc>,
    id: ProviderId,
    lat: f64,
    lon: f64,
) -> DateTime<FixedOffset> {
    dt.with_timezone(&local_offset(id, lat, lon, dt))
}

/// Rewrite an RFC 3339 stamp (or one without seconds) into the provider's
/// local wall clock. Unreadable stamps stay as they are.
pub(crate) fn to_local_rfc3339(ts: &str, id: ProviderId, lat: f64, lon: f64) -> String {
    match crate::api::parse_ts(ts) {
        Some(parsed) => {
            let utc = parsed.with_timezone(&Utc);
            to_local_dt(utc, id, lat, lon).to_rfc3339()
        }
        None => ts.to_string(),
    }
}

pub(crate) fn local_date_offset(
    id: ProviderId,
    lat: f64,
    lon: f64,
    date: &str,
) -> FixedOffset {
    NaiveDate::parse_from_str(date, "%Y-%m-%d")
        .ok()
        .and_then(|day| day.and_hms_opt(12, 0, 0))
        .map(|noon| local_offset(id, lat, lon, noon.and_utc()))
        .unwrap_or_else(|| FixedOffset::east_opt(0).expect("UTC"))
}

/// `date` at `hour` local wall time as RFC 3339.
pub(crate) fn local_stamp(date: &str, hour: u32, offset: FixedOffset) -> String {
    let Ok(day) = NaiveDate::parse_from_str(date, "%Y-%m-%d") else {
        return format!("{date}T{hour:02}:00:00+00:00");
    };
    day.and_hms_opt(hour, 0, 0)
        .and_then(|naive| naive.and_local_timezone(offset).single())
        .map(|dt| dt.to_rfc3339())
        .unwrap_or_else(|| format!("{date}T{hour:02}:00:00+00:00"))
}

/// Rough solar day (07:00–19:00 local solar time) from a UTC hour and lon.
pub(crate) fn is_solar_day(hour_utc: i64, lon: f64) -> bool {
    let local = (hour_utc + (lon / 15.0).round() as i64).rem_euclid(24);
    (7..19).contains(&local)
}

pub(crate) fn is_solar_day_ts(ts: &str, lon: f64) -> bool {
    crate::api::parse_ts(ts)
        .map(|t| is_solar_day(t.with_timezone(&Utc).hour() as i64, lon))
        .unwrap_or_else(|| is_solar_day(Utc::now().hour() as i64, lon))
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

// ---- fetch facades (used by api.rs, FFI and the Linux frontend) ----

/// Current-condition icon from station values, so a provider does not have
/// to download its whole forecast just for one icon.
pub(crate) fn current_icon(
    temp_c: Option<f64>,
    precip_mm: Option<f64>,
    visibility_m: Option<f64>,
    sunny: Option<bool>,
    lon: f64,
) -> (Option<String>, Option<String>) {
    let day = is_solar_day(Utc::now().hour() as i64, lon);
    let (condition, icon) = if precip_mm.unwrap_or(0.0) > 0.05 {
        if temp_c.unwrap_or(10.0) < 1.0 {
            ("snow", "snow")
        } else {
            ("rain", "rain")
        }
    } else if visibility_m.is_some_and(|v| v < 1000.0) {
        ("fog", "fog")
    } else if sunny == Some(true) {
        ("dry", if day { "clear-day" } else { "clear-night" })
    } else {
        ("dry", if day { "partly-cloudy-day" } else { "partly-cloudy-night" })
    };
    (Some(condition.to_string()), Some(icon.to_string()))
}

use crate::api::{AlertsResponse, ApiResult, CurrentResponse, WeatherResponse};
use crate::biowetter::BiowetterReport;
use crate::cache::Cache;
use crate::fire_danger::FireDangerReport;
use crate::pollen::PollenReport;
use crate::radar::{Nowcast, RadarFrames};
use crate::report::DwdReport;
use crate::storms::StormData;
use crate::uv::OfficialUvReport;
use crate::warning_map::WarningMap;
use chrono::{DateTime, Datelike, Duration, FixedOffset, NaiveDate, Timelike, Utc, Weekday};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration as StdDuration, Instant};

/// Short-lived body cache shared by all clients in a process. It dedupes
/// the dashboard's alert+warning-map pair and widget/app radar calls without
/// touching the persistent cache (these responses are live data).
struct CachedBody {
    at: Instant,
    bytes: Vec<u8>,
}

static BODY_CACHE: OnceLock<Mutex<HashMap<String, CachedBody>>> = OnceLock::new();
const MAX_BODY_CACHE_ENTRIES: usize = 160;

pub(crate) fn cached_get_bytes(
    url: &str,
    params: &[(&str, String)],
    limit: u64,
    ttl: StdDuration,
) -> ApiResult<Vec<u8>> {
    let key = format!("{url}?{params:?}");
    let cell = BODY_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(entry) = cell.lock().unwrap().get(&key) {
        if entry.at.elapsed() < ttl {
            return Ok(entry.bytes.clone());
        }
    }
    let bytes = crate::api::get_bytes_url(url, params, limit)?;
    {
        let mut map = cell.lock().unwrap();
        if map.len() >= MAX_BODY_CACHE_ENTRIES {
            map.retain(|_, entry| entry.at.elapsed() < ttl);
            if map.len() >= MAX_BODY_CACHE_ENTRIES {
                map.clear();
            }
        }
        map.insert(key, CachedBody { at: Instant::now(), bytes: bytes.clone() });
    }
    Ok(bytes)
}

/// Mark a response as delivered by the Open-Meteo fallback so the sources
/// footer credits it (the flag survives in the offline cache).
pub(crate) trait MarkFallback {
    fn mark_fallback(&mut self);
}

impl MarkFallback for CurrentResponse {
    fn mark_fallback(&mut self) { self.fallback = true; }
}

impl MarkFallback for WeatherResponse {
    fn mark_fallback(&mut self) { self.fallback = true; }
}

/// Keep serving weather when a national service is down: retry the request at
/// Open-Meteo. A failed fallback returns both errors, so offline handling and
/// cached data still work as before.
pub(crate) fn with_open_meteo_fallback<T: MarkFallback>(
    primary: ApiResult<T>,
    fallback: impl FnOnce() -> ApiResult<T>,
) -> ApiResult<T> {
    match primary {
        Ok(value) => Ok(value),
        Err(primary_error) => match fallback() {
            Ok(mut value) => {
                value.mark_fallback();
                Ok(value)
            }
            Err(fallback_error) => Err(format!("{primary_error}; fallback: {fallback_error}")),
        },
    }
}

pub fn current_weather(lat: f64, lon: f64, tz: &str) -> ApiResult<CurrentResponse> {
    let id = resolve(lat, lon);
    let primary = match id {
        ProviderId::Dwd => dwd::current_weather(lat, lon, tz),
        ProviderId::GeoSphere => geosphere::current_weather(lat, lon),
        ProviderId::Smhi => smhi::current_weather(lat, lon),
        ProviderId::Nws => nws::current_weather(lat, lon),
        ProviderId::Eccc => eccc::current_weather(lat, lon),
        ProviderId::MetNo => metno::current_weather(lat, lon),
        ProviderId::Dmi => dmi::current_weather(lat, lon),
        ProviderId::Fmi => fmi::current_weather(lat, lon),
        ProviderId::OpenMeteo => open_meteo::current_weather(lat, lon),
    };
    if id == ProviderId::OpenMeteo {
        return primary;
    }
    with_open_meteo_fallback(primary, || open_meteo::current_weather(lat, lon))
}

pub fn weather(lat: f64, lon: f64, date: &str, last_date: &str, tz: &str) -> ApiResult<WeatherResponse> {
    let id = resolve(lat, lon);
    let primary = match id {
        ProviderId::Dwd => dwd::weather(lat, lon, date, last_date, tz),
        ProviderId::GeoSphere => geosphere::weather(lat, lon),
        ProviderId::Smhi => smhi::weather(lat, lon),
        ProviderId::Nws => nws::weather(lat, lon),
        ProviderId::Eccc => eccc::weather(lat, lon),
        ProviderId::MetNo => metno::weather(lat, lon),
        ProviderId::Dmi => dmi::weather(lat, lon),
        ProviderId::Fmi => fmi::weather(lat, lon),
        ProviderId::OpenMeteo => open_meteo::weather(lat, lon),
    };
    if id == ProviderId::OpenMeteo {
        return primary;
    }
    with_open_meteo_fallback(primary, || open_meteo::weather(lat, lon))
}

pub fn history_day(lat: f64, lon: f64, date: &str, last_date: &str, tz: &str) -> ApiResult<Option<WeatherResponse>> {
    let day = date.get(..10).unwrap_or(date);
    let id = resolve(lat, lon);
    let primary = match id {
        ProviderId::Dwd => dwd::history_day(lat, lon, date, last_date, tz),
        ProviderId::GeoSphere => geosphere::history_day(lat, lon, day),
        ProviderId::Smhi | ProviderId::MetNo => Ok(None),
        ProviderId::Nws => nws::history_day(lat, lon, day),
        ProviderId::Eccc => eccc::history_day(lat, lon, day),
        ProviderId::Dmi => dmi::history_day(lat, lon, day),
        ProviderId::Fmi => fmi::history_day(lat, lon, day),
        ProviderId::OpenMeteo => open_meteo::history_day(lat, lon, day),
    };
    if id == ProviderId::OpenMeteo {
        return primary;
    }
    match primary {
        Ok(value) => Ok(value),
        Err(primary_error) => match open_meteo::history_day(lat, lon, day) {
            Ok(mut value) => {
                if let Some(response) = &mut value {
                    response.mark_fallback();
                }
                Ok(value)
            }
            Err(fallback_error) => Err(format!("{primary_error}; fallback: {fallback_error}")),
        },
    }
}

pub fn alerts(lat: f64, lon: f64, tz: &str) -> ApiResult<AlertsResponse> {
    match resolve(lat, lon) {
        ProviderId::Dwd => dwd::alerts(lat, lon, tz),
        ProviderId::GeoSphere => geosphere::alerts(lat, lon),
        ProviderId::Smhi => smhi::alerts(lat, lon),
        ProviderId::Nws => nws::alerts(lat, lon),
        ProviderId::Eccc => eccc::alerts(lat, lon),
        ProviderId::MetNo => metno::alerts(lat, lon),
        ProviderId::Dmi => Ok(AlertsResponse { alerts: Vec::new(), location: None, civil_failed: false }),
        ProviderId::Fmi => fmi::alerts(lat, lon),
        ProviderId::OpenMeteo => Ok(AlertsResponse { alerts: Vec::new(), location: None, civil_failed: false }),
    }
}

pub fn storms(lat: f64, lon: f64, now: DateTime<Utc>) -> ApiResult<StormData> {
    match resolve(lat, lon) {
        ProviderId::Dwd => dwd::storms(lat, lon, now),
        ProviderId::Dmi => dmi::storms(lat, lon, now),
        ProviderId::Fmi => fmi::storms(lat, lon, now),
        _ => Ok(StormData::default()),
    }
}

pub fn storms_local(lat: f64, lon: f64, now: DateTime<Utc>) -> ApiResult<StormData> {
    match resolve(lat, lon) {
        ProviderId::Dwd => dwd::storms_local(lat, lon, now),
        ProviderId::Dmi => dmi::storms_local(lat, lon, now),
        ProviderId::Fmi => fmi::storms_local(lat, lon, now),
        _ => Ok(StormData::default()),
    }
}

pub fn warning_map(lat: f64, lon: f64, now: DateTime<Utc>) -> ApiResult<WarningMap> {
    match resolve(lat, lon) {
        ProviderId::Dwd => dwd::warning_map(lat, lon, now),
        ProviderId::GeoSphere => geosphere::warning_map(lat, lon),
        ProviderId::Smhi => smhi::warning_map(lat, lon),
        ProviderId::Nws => nws::warning_map(lat, lon),
        ProviderId::Eccc => eccc::warning_map(lat, lon),
        ProviderId::MetNo => metno::warning_map(lat, lon),
        ProviderId::Fmi => fmi::warning_map(lat, lon),
        _ => Ok(WarningMap::default()),
    }
}

pub fn official_uv(lat: f64, lon: f64) -> ApiResult<Option<OfficialUvReport>> {
    match resolve(lat, lon) {
        ProviderId::Dwd => dwd::official_uv(lat, lon),
        ProviderId::Eccc => eccc::official_uv(lat, lon),
        _ => Ok(None),
    }
}

pub fn pollen(lat: f64, lon: f64) -> ApiResult<Option<PollenReport>> {
    match resolve(lat, lon) {
        ProviderId::Dwd => dwd::pollen(lat, lon),
        _ => Ok(None),
    }
}

pub fn biowetter(lat: f64, lon: f64) -> ApiResult<Option<BiowetterReport>> {
    match resolve(lat, lon) {
        ProviderId::Dwd => dwd::biowetter(lat, lon),
        _ => Ok(None),
    }
}

pub fn fire_danger(cache: &Cache, lat: f64, lon: f64) -> ApiResult<Option<FireDangerReport>> {
    match resolve(lat, lon) {
        ProviderId::Dwd => dwd::fire_danger(cache, lat, lon),
        ProviderId::Smhi => smhi::fire_danger(lat, lon),
        _ => Ok(None),
    }
}

pub fn report(lat: f64, lon: f64, state: Option<&str>) -> ApiResult<Option<DwdReport>> {
    match resolve(lat, lon) {
        ProviderId::Dwd => dwd::report(lat, lon, state),
        ProviderId::Nws => nws::report(lat, lon),
        ProviderId::Eccc => eccc::report(lat, lon),
        _ => Ok(None),
    }
}

pub fn rain_nowcast(lat: f64, lon: f64, tz: &str, now: DateTime<Utc>) -> ApiResult<Option<Nowcast>> {
    match resolve(lat, lon) {
        ProviderId::Dwd => {
            let date = (now - Duration::minutes(15)).to_rfc3339();
            let last = (now + Duration::hours(2)).to_rfc3339();
            dwd::rain_nowcast(lat, lon, 20_000, &date, &last, tz, now)
        }
        ProviderId::GeoSphere => geosphere::rain_nowcast(lat, lon, now),
        ProviderId::MetNo => metno::rain_nowcast(lat, lon, now),
        _ => Ok(None),
    }
}

/// EPSG:3857 bbox (min_x, min_y, max_x, max_y) and its lat/lon bounds for a
/// ground radius around a point. Mercator metres stretch by 1/cos(lat), so a
/// fixed ±150 km in projected metres would shrink the real area far north.
pub(crate) fn wms_mercator_box(
    lat: f64,
    lon: f64,
    radius_m: f64,
) -> (f64, f64, f64, f64, f64, f64, f64, f64) {
    const R: f64 = 6378137.0;
    let x = lon.to_radians() * R;
    let y = R * (lat.to_radians().tan() + 1.0 / lat.to_radians().cos()).ln();
    let half = radius_m / lat.to_radians().cos().abs().max(0.15);
    let (min_x, min_y, max_x, max_y) = (x - half, y - half, x + half, y + half);
    let (north, south, west, east) =
        crate::radar::mercator_m_bbox_to_latlon(min_x, min_y, max_x, max_y);
    (min_x, min_y, max_x, max_y, north, south, west, east)
}

/// Radar animation frames for the map. DWD keeps its compressed Bright Sky
/// response in the frontends and decodes one frame on demand, so this
/// facade only serves providers that deliver finished Mercator images.
/// `coverage` is a `radar-coverage` setting; SMHI always returns its national
/// composite, NWS and ECCC honour the radius.
pub fn radar_frames(lat: f64, lon: f64, coverage: &str) -> ApiResult<RadarFrames> {
    match resolve(lat, lon) {
        ProviderId::Smhi => smhi::radar_frames(lat, lon),
        ProviderId::Nws => nws::radar_frames(lat, lon, coverage),
        ProviderId::Eccc => eccc::radar_frames(lat, lon, coverage),
        _ => Ok(RadarFrames::default()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wms_box_keeps_the_ground_radius_far_north() {
        // 150 km radius = 300 km diameter ≈ 2.7 degrees of latitude, at the
        // equator and at 60°N alike (Mercator metres stretch with latitude).
        for lat in [0.0, 60.0] {
            let (_, _, _, _, north, south, _, _) = wms_mercator_box(lat, 10.0, 150_000.0);
            let span = north - south;
            assert!((span - 2.695).abs() < 0.02, "lat {lat}: {span}");
        }
    }

    #[test]
    fn active_attribution_follows_the_place_and_used_sources() {
        let names = |list: Vec<(&'static str, &'static str)>| {
            list.into_iter().map(|(name, _)| name).collect::<Vec<_>>()
        };
        assert!(active_attribution(None, UsedSources::default()).is_empty());

        // New York: NWS only, no DWD or German extras.
        let nws = names(active_attribution(
            Some(ProviderId::Nws),
            UsedSources { air: true, sun: true, alerts: true, ..UsedSources::default() },
        ));
        assert!(nws.iter().any(|n| n.contains("National Weather Service")), "{nws:?}");
        assert!(!nws.iter().any(|n| n.contains("DWD")), "{nws:?}");
        assert!(nws.iter().any(|n| n.contains("Open-Meteo")), "{nws:?}");
        assert!(nws.iter().any(|n| n.contains("sunrise-sunset")), "{nws:?}");
        // NWS places have the radar map, so the map credits belong here.
        assert!(nws.iter().any(|n| n.contains("OpenFreeMap")), "map sources: {nws:?}");

        let nws_only = names(active_attribution(Some(ProviderId::Nws), UsedSources::default()));
        assert_eq!(
            nws_only,
            vec![
                "NOAA / National Weather Service",
                "OpenFreeMap",
                "© OpenMapTiles",
                "Data from OpenStreetMap",
            ]
        );

        // Stockholm: SMHI plus VMA when civil warnings were actually loaded.
        let smhi = names(active_attribution(
            Some(ProviderId::Smhi),
            UsedSources { alerts: true, ..UsedSources::default() },
        ));
        assert!(smhi.iter().any(|n| n.contains("SMHI")), "{smhi:?}");
        assert!(smhi.iter().any(|n| n.contains("VMA")), "{smhi:?}");
        assert!(!smhi.iter().any(|n| n.contains("DWD")), "{smhi:?}");

        // Germany: DWD first, no duplicated Open-Meteo entries.
        let dwd = names(active_attribution(
            Some(ProviderId::Dwd),
            UsedSources { air: true, pressure: true, alerts: true, ..UsedSources::default() },
        ));
        assert!(dwd.first().is_some_and(|n| n.contains("DWD")), "{dwd:?}");
        assert_eq!(
            dwd.iter().filter(|n| n.contains("Open-Meteo")).count(),
            1,
            "{dwd:?}",
        );

        // Austria has warnings but no radar, so no map attribution.
        let at = names(active_attribution(Some(ProviderId::GeoSphere), UsedSources::default()));
        assert_eq!(at, vec!["GeoSphere Austria (CC BY 4.0)"]);

        // Open-Meteo fallback lists itself once, not twice.
        let om = names(active_attribution(
            Some(ProviderId::OpenMeteo),
            UsedSources { air: true, pressure: true, ..UsedSources::default() },
        ));
        assert_eq!(om.iter().filter(|n| n.contains("Open-Meteo")).count(), 1, "{om:?}");

        // A DWD place served through the Open-Meteo fallback credits Open-Meteo
        // even when air quality and pressure were not loaded.
        let fallback = names(active_attribution(
            Some(ProviderId::Dwd),
            UsedSources { fallback: true, ..UsedSources::default() },
        ));
        assert_eq!(
            fallback.iter().filter(|n| n.contains("Open-Meteo")).count(),
            1,
            "{fallback:?}",
        );
    }

    #[test]
    fn open_meteo_fallback_marks_only_fallback_answers() {
        let answer = || WeatherResponse { weather: Vec::new(), fallback: false };

        let primary = with_open_meteo_fallback::<WeatherResponse>(Ok(answer()), || panic!("primary answer must not fall back"))
            .expect("primary answer");
        assert!(!primary.fallback);

        let mut calls = 0;
        let fallback = with_open_meteo_fallback::<WeatherResponse>(Err("HTTP 502".into()), || {
            calls += 1;
            Ok(answer())
        })
        .expect("fallback answer");
        assert!(fallback.fallback);
        assert_eq!(calls, 1);

        // Both providers down: keep both errors for the offline handling.
        let error = with_open_meteo_fallback::<WeatherResponse>(Err("HTTP 502".into()), || Err("offline".into()))
            .expect_err("both failed");
        assert!(error.contains("502") && error.contains("offline"), "{error}");
    }

    #[test]
    fn dwd_caps_differ_from_fallback() {
        let d = capabilities(ProviderId::Dwd);
        assert!(d.radar && d.warnings && d.pollen && d.storms);
        assert_eq!(d.forecast_days, 10);
        let o = capabilities(ProviderId::OpenMeteo);
        assert!(!o.radar && !o.warnings && !o.station && !o.pollen);
        assert!(o.history);
        assert_eq!(o.forecast_days, 10);
    }

    #[test]
    fn radar_frame_stamps_use_the_provider_wall_clock() {
        assert_eq!(
            to_local_rfc3339("2026-12-13T15:25:00+00:00", ProviderId::Smhi, 59.33, 18.07),
            "2026-12-13T16:25:00+01:00"
        );
        assert_eq!(
            to_local_rfc3339("2026-06-13T15:25:00+00:00", ProviderId::Smhi, 59.33, 18.07),
            "2026-06-13T17:25:00+02:00"
        );
    }

    #[test]
    fn local_offsets_follow_winter_and_summer() {
        let winter = crate::api::parse_ts("2026-01-15T12:00:00Z").unwrap().with_timezone(&Utc);
        let summer = crate::api::parse_ts("2026-07-15T12:00:00Z").unwrap().with_timezone(&Utc);
        let offset = |id, lat, lon, at| local_offset(id, lat, lon, at).local_minus_utc() / 3600;
        assert_eq!(offset(ProviderId::GeoSphere, 48.2, 16.4, winter), 1);
        assert_eq!(offset(ProviderId::GeoSphere, 48.2, 16.4, summer), 2);
        assert_eq!(offset(ProviderId::Smhi, 59.3, 18.1, winter), 1);
        assert_eq!(offset(ProviderId::Smhi, 59.3, 18.1, summer), 2);
        assert_eq!(offset(ProviderId::MetNo, 59.9, 10.8, winter), 1);
        assert_eq!(offset(ProviderId::MetNo, 59.9, 10.8, summer), 2);
        assert_eq!(offset(ProviderId::Fmi, 60.2, 24.9, winter), 2);
        assert_eq!(offset(ProviderId::Fmi, 60.2, 24.9, summer), 3);
        assert_eq!(offset(ProviderId::Dmi, 55.7, 12.6, winter), 1);
        assert_eq!(offset(ProviderId::Dmi, 55.7, 12.6, summer), 2);
        assert_eq!(offset(ProviderId::Dmi, 64.2, -51.7, winter), -2);
        assert_eq!(offset(ProviderId::Dmi, 64.2, -51.7, summer), -2);
        assert_eq!(offset(ProviderId::Eccc, 43.7, -79.4, winter), -5);
        assert_eq!(offset(ProviderId::Eccc, 43.7, -79.4, summer), -4);
        assert_eq!(offset(ProviderId::Eccc, 49.3, -123.1, winter), -8);
        assert_eq!(offset(ProviderId::Eccc, 49.3, -123.1, summer), -7);
        assert_eq!(offset(ProviderId::Nws, 40.7, -74.0, winter), -5);
        assert_eq!(offset(ProviderId::Nws, 40.7, -74.0, summer), -4);
        assert_eq!(offset(ProviderId::Nws, 21.3, -157.9, winter), -10);
        assert_eq!(offset(ProviderId::Nws, 21.3, -157.9, summer), -10);
        assert_eq!(offset(ProviderId::Nws, 61.2, -149.9, winter), -9);
        assert_eq!(offset(ProviderId::Nws, 61.2, -149.9, summer), -8);
    }

    #[test]
    fn eu_dst_switches_at_the_last_sunday_march() {
        let before = crate::api::parse_ts("2026-03-29T00:59:00Z").unwrap().with_timezone(&Utc);
        let after = crate::api::parse_ts("2026-03-29T01:00:00Z").unwrap().with_timezone(&Utc);
        assert_eq!(local_offset(ProviderId::GeoSphere, 48.2, 16.4, before).local_minus_utc(), 3600);
        assert_eq!(local_offset(ProviderId::GeoSphere, 48.2, 16.4, after).local_minus_utc(), 7200);
    }

    #[test]
    fn timestamps_without_seconds_get_local_wall_time() {
        assert_eq!(
            to_local_rfc3339("2026-12-13T13:00+00:00", ProviderId::GeoSphere, 48.2, 16.4),
            "2026-12-13T14:00:00+01:00"
        );
        assert_eq!(
            to_local_rfc3339("2026-12-13T13:00:00Z", ProviderId::Fmi, 60.2, 24.9),
            "2026-12-13T15:00:00+02:00"
        );
        let off = local_date_offset(ProviderId::Fmi, 60.2, 24.9, "2026-12-13");
        assert_eq!(local_stamp("2026-12-13", 12, off), "2026-12-13T12:00:00+02:00");
    }

    #[test]
    fn body_cache_dedupes_identical_requests() {        use std::io::{Read, Write};
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    if stream.read(&mut byte).unwrap_or(0) == 0 { break; }
                    head.push(byte[0]);
                }
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
            }
        });
        let ttl = std::time::Duration::from_secs(60);
        assert_eq!(cached_get_bytes(&url, &[], 1024, ttl).unwrap(), b"ok");
        // Same URL and params: served from memory, no second request.
        assert_eq!(cached_get_bytes(&url, &[], 1024, ttl).unwrap(), b"ok");
        // Different params: a new request reaches the server.
        assert_eq!(cached_get_bytes(&url, &[("q", "1".to_string())], 1024, ttl).unwrap(), b"ok");
        server.join().unwrap();
    }
}
