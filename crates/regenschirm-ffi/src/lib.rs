//! UniFFI bridge over `regenschirm-core` for Android and Wear OS.
//!
//! All methods are blocking; the platform calls them on a background
//! dispatcher. The internal mutex is only held to read/write state, never
//! during an HTTP request, so parallel fetches do not serialise.

uniffi::setup_scaffolding!();

use regenschirm_core::air::{AqiLevel, AirResponse};
use regenschirm_core::alerts::{self, visible_alerts};
use regenschirm_core::api::{self, AlertSource, AlertsResponse, CurrentResponse, RadarResponse, WeatherResponse};
use regenschirm_core::cache::{Cache, MAX_AGE_SECS};
use regenschirm_core::daily;
use regenschirm_core::fire_danger::{self, FireDangerReport};
use regenschirm_core::flood::FloodReport;
use regenschirm_core::history::{self, YearChoice};
use regenschirm_core::i18n::{Lang, set_lang, tr, tr_fmt};
use regenschirm_core::location::{self, Place, SavedLocation};
use regenschirm_core::notifications::{self, NotificationChannel as CoreChannel};
use regenschirm_core::pollen::{PollenKind, PollenReport};
use regenschirm_core::pressure::{self, Analysis, Influence};
use regenschirm_core::radar::{self, Nowcast, RadarFrameData, RadarFrames};
use regenschirm_core::report::{self, DwdReport};
use regenschirm_core::settings::{AppSettings, radar_request_for};
use regenschirm_core::storms::{self, StormData};
use regenschirm_core::sun::{self, SunResponse};
use regenschirm_core::tone::{self, Tone};
use regenschirm_core::ttl;
use regenschirm_core::units::{self, Units};
use regenschirm_core::uv::DwdUvReport;
use regenschirm_core::viewmodel::{self, MetricKind};
use regenschirm_core::warning_map::{self, WarningMap};
use chrono::{DateTime, Datelike, FixedOffset, Timelike, Utc};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(uniffi::Error, Debug)]
pub enum FfiError {
    Message { msg: String },
}

impl std::fmt::Display for FfiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FfiError::Message { msg } => write!(f, "{msg}"),
        }
    }
}
impl std::error::Error for FfiError {}
fn err(e: String) -> FfiError { FfiError::Message { msg: e } }

#[derive(uniffi::Record, Debug, Clone)]
pub struct FfiAppSettings {
    pub location_mode: String,
    pub city_name: String,
    pub city_lat: f64,
    pub city_lon: f64,
    pub saved_locations: String,
    pub show_state: bool,
    pub show_country: bool,
    pub language: String,
    pub unit_temperature: String,
    pub unit_wind: String,
    pub unit_pressure: String,
    pub unit_precipitation: String,
    pub unit_visibility: String,
    pub color_scheme: String,
    pub weather_background: bool,
    pub autoplay: bool,
    pub radar_coverage: String,
    pub notify_warnings: bool,
    pub notify_warning_min_severity: String,
    pub notify_saved_places: bool,
    pub notify_rain: bool,
    pub notify_storms: bool,
    pub notify_pollen: bool,
    pub notify_aurora: bool,
    pub pollen_filter: Vec<String>,
    pub hidden_tiles: Vec<String>,
    pub pinned_tiles: Vec<String>,
    pub map_show_warnings: bool,
    pub horizon_extend: bool,
    pub confidence_band: bool,
    pub notified_alerts: Vec<String>,
    pub last_rain_notify: i64,
    pub last_storm_notify: i64,
    pub last_pollen_notify_date: String,
    pub last_aurora_notify: i64,
}

impl From<FfiAppSettings> for AppSettings {
    fn from(s: FfiAppSettings) -> Self {
        AppSettings {
            location_mode: s.location_mode, city_name: s.city_name, city_lat: s.city_lat,
            city_lon: s.city_lon, saved_locations: s.saved_locations, language: s.language,
            show_state: s.show_state, show_country: s.show_country,
            unit_temperature: s.unit_temperature, unit_wind: s.unit_wind,
            unit_pressure: s.unit_pressure, unit_precipitation: s.unit_precipitation,
            unit_visibility: s.unit_visibility, color_scheme: s.color_scheme,
            weather_background: s.weather_background, autoplay: s.autoplay,
            radar_coverage: s.radar_coverage, notify_warnings: s.notify_warnings,
            notify_warning_min_severity: s.notify_warning_min_severity,
            notify_saved_places: s.notify_saved_places,
            notify_rain: s.notify_rain, notify_storms: s.notify_storms,
            notify_pollen: s.notify_pollen, notify_aurora: s.notify_aurora,
            pollen_filter: s.pollen_filter,
            hidden_tiles: s.hidden_tiles, pinned_tiles: s.pinned_tiles,
            map_show_warnings: s.map_show_warnings, horizon_extend: s.horizon_extend,
            confidence_band: s.confidence_band,
            notified_alerts: s.notified_alerts,
            last_rain_notify: s.last_rain_notify, last_storm_notify: s.last_storm_notify,
            last_pollen_notify_date: s.last_pollen_notify_date,
            last_aurora_notify: s.last_aurora_notify,
        }
    }
}

impl From<&AppSettings> for FfiAppSettings {
    fn from(s: &AppSettings) -> Self {
        FfiAppSettings {
            location_mode: s.location_mode.clone(), city_name: s.city_name.clone(),
            city_lat: s.city_lat, city_lon: s.city_lon, saved_locations: s.saved_locations.clone(),
            show_state: s.show_state, show_country: s.show_country,
            language: s.language.clone(), unit_temperature: s.unit_temperature.clone(),
            unit_wind: s.unit_wind.clone(), unit_pressure: s.unit_pressure.clone(),
            unit_precipitation: s.unit_precipitation.clone(),
            unit_visibility: s.unit_visibility.clone(), color_scheme: s.color_scheme.clone(),
            weather_background: s.weather_background, autoplay: s.autoplay,
            radar_coverage: s.radar_coverage.clone(), notify_warnings: s.notify_warnings,
            notify_warning_min_severity: s.notify_warning_min_severity.clone(),
            notify_saved_places: s.notify_saved_places,
            notify_rain: s.notify_rain, notify_storms: s.notify_storms,
            notify_pollen: s.notify_pollen, notify_aurora: s.notify_aurora,
            pollen_filter: s.pollen_filter.clone(),
            hidden_tiles: s.hidden_tiles.clone(), pinned_tiles: s.pinned_tiles.clone(),
            map_show_warnings: s.map_show_warnings, horizon_extend: s.horizon_extend,
            confidence_band: s.confidence_band,
            notified_alerts: s.notified_alerts.clone(),
            last_rain_notify: s.last_rain_notify, last_storm_notify: s.last_storm_notify,
            last_pollen_notify_date: s.last_pollen_notify_date.clone(),
            last_aurora_notify: s.last_aurora_notify,
        }
    }
}

#[derive(uniffi::Record, Debug, Clone)]
pub struct FfiPlace { pub name: String, pub lat: f64, pub lon: f64 }

#[derive(uniffi::Record, Debug, Clone)]
pub struct FfiLocation { pub lat: f64, pub lon: f64, pub city: Option<String>, pub ip: bool }

#[derive(uniffi::Record, Debug, Clone, Default)]
pub struct FfiStaleFlags {
    pub current: bool, pub weather: bool, pub alerts: bool, pub radar: bool,
    pub storms: bool, pub warning_map: bool, pub air: bool, pub uv: bool,
    pub sun: bool, pub pressure: bool, pub pollen: bool, pub biowetter: bool,
    pub fire_danger: bool, pub flood: bool, pub report: bool,
    pub aurora: bool, pub climate: bool,
}

#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum FfiMetricKind {
    Wind, Pressure, Visibility, Humidity, CloudCover, Precipitation, Sunshine,
    Sun, AirQuality, UvIndex, Moon, Pollen, Biowetter, FireDanger, Flood, Aurora,
}

impl From<MetricKind> for FfiMetricKind {
    fn from(k: MetricKind) -> Self {
        match k {
            MetricKind::Wind => Self::Wind, MetricKind::Pressure => Self::Pressure,
            MetricKind::Visibility => Self::Visibility, MetricKind::Humidity => Self::Humidity,
            MetricKind::CloudCover => Self::CloudCover, MetricKind::Precipitation => Self::Precipitation,
            MetricKind::Sunshine => Self::Sunshine, MetricKind::Sun => Self::Sun,
            MetricKind::AirQuality => Self::AirQuality, MetricKind::UvIndex => Self::UvIndex,
            MetricKind::Moon => Self::Moon, MetricKind::Pollen => Self::Pollen,
            MetricKind::Biowetter => Self::Biowetter, MetricKind::FireDanger => Self::FireDanger,
            MetricKind::Flood => Self::Flood,
            MetricKind::Aurora => Self::Aurora,
        }
    }
}

impl From<FfiMetricKind> for MetricKind {
    fn from(k: FfiMetricKind) -> Self {
        match k {
            FfiMetricKind::Wind => Self::Wind, FfiMetricKind::Pressure => Self::Pressure,
            FfiMetricKind::Visibility => Self::Visibility, FfiMetricKind::Humidity => Self::Humidity,
            FfiMetricKind::CloudCover => Self::CloudCover, FfiMetricKind::Precipitation => Self::Precipitation,
            FfiMetricKind::Sunshine => Self::Sunshine, FfiMetricKind::Sun => Self::Sun,
            FfiMetricKind::AirQuality => Self::AirQuality, FfiMetricKind::UvIndex => Self::UvIndex,
            FfiMetricKind::Moon => Self::Moon, FfiMetricKind::Pollen => Self::Pollen,
            FfiMetricKind::Biowetter => Self::Biowetter, FfiMetricKind::FireDanger => Self::FireDanger,
            FfiMetricKind::Flood => Self::Flood,
            FfiMetricKind::Aurora => Self::Aurora,
        }
    }
}

#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum FfiAlertSource { Dwd, Nina, Katwarn, Biowapp, Lhp, Police }

impl From<AlertSource> for FfiAlertSource {
    fn from(source: AlertSource) -> Self {
        match source {
            AlertSource::Dwd => Self::Dwd,
            AlertSource::Nina => Self::Nina,
            AlertSource::Katwarn => Self::Katwarn,
            AlertSource::Biowapp => Self::Biowapp,
            AlertSource::Lhp => Self::Lhp,
            AlertSource::Police => Self::Police,
        }
    }
}

#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum FfiBriefingTarget {
    Alerts,
    Radar,
    Metric { kind: FfiMetricKind },
    Report,
}

#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum FfiBriefingLevel { CivilAlert, Warning, Info, Calm }

#[derive(uniffi::Record, Debug, Clone)]
pub struct FfiBriefing {
    pub text: String,
    pub target: FfiBriefingTarget,
    pub level: FfiBriefingLevel,
}

impl From<viewmodel::BriefingModel> for FfiBriefing {
    fn from(b: viewmodel::BriefingModel) -> Self {
        let target = match b.target {
            viewmodel::BriefingTarget::Alerts => FfiBriefingTarget::Alerts,
            viewmodel::BriefingTarget::Radar => FfiBriefingTarget::Radar,
            viewmodel::BriefingTarget::Metric(kind) => {
                FfiBriefingTarget::Metric { kind: kind.into() }
            }
            viewmodel::BriefingTarget::Report => FfiBriefingTarget::Report,
        };
        let level = match b.level {
            viewmodel::BriefingLevel::CivilAlert => FfiBriefingLevel::CivilAlert,
            viewmodel::BriefingLevel::Warning => FfiBriefingLevel::Warning,
            viewmodel::BriefingLevel::Info => FfiBriefingLevel::Info,
            viewmodel::BriefingLevel::Calm => FfiBriefingLevel::Calm,
        };
        Self { text: b.text, target, level }
    }
}

#[derive(uniffi::Record, Debug, Clone)]
pub struct FfiAlert {
    pub id: i64, pub severity: Option<String>, pub event: String, pub headline: String,
    pub description: String, pub instruction: Option<String>, pub onset: String,
    pub expires: Option<String>, pub color_hex: String, pub validity: String,
    pub source: FfiAlertSource, pub source_label: String,
    pub is_civil: bool,
    pub area_desc: Option<String>, pub sender_name: Option<String>,
    pub url: Option<String>,
    pub is_cancel: bool,
    /// Preformatted plain text for the clipboard or a share sheet.
    pub share_text: String,
}

#[derive(uniffi::Record, Debug, Clone)]
pub struct FfiHourlyRecord {
    pub timestamp: String,
    pub time_text: String,
    pub temp_text: Option<String>,
    /// Preformatted one-line summary shown when this hour is selected.
    pub summary: String,
    pub temp_c: Option<f64>, pub precip_mm: Option<f64>, pub precip_prob: Option<f64>,
    pub humidity: Option<f64>, pub wind_kmh: Option<f64>, pub wind_dir: Option<f64>,
    pub gust_kmh: Option<f64>, pub icon: Option<String>, pub condition: Option<String>,
    pub solar: Option<f64>, pub sunshine_min: Option<f64>,
    /// Opt-in 10–90 % ensemble temperature band for this hour.
    pub temp_p10_c: Option<f64>, pub temp_p90_c: Option<f64>,
    /// Preformatted chart labels ("0,6 mm", "18,0 km/h", "N").
    pub precip_text: Option<String>, pub wind_text: Option<String>,
    pub wind_dir_text: Option<String>,
}

#[derive(uniffi::Record, Debug, Clone)]
pub struct FfiDayPeriod {
    pub temp_max: Option<f64>, pub precip_sum: f64,
    pub temp_text: Option<String>, pub precip_text: String,
    pub kind: Option<String>, pub icon: Option<String>,
}

#[derive(uniffi::Record, Debug, Clone)]
pub struct FfiDailyRow {
    pub date: String, pub weekday: String,
    pub tmin: Option<f64>, pub tmax: Option<f64>, pub precip_sum: f64, pub prob_max: f64,
    pub tmin_text: Option<String>, pub tmax_text: Option<String>,
    pub precip_text: String, pub wind_text: Option<String>, pub gust_text: Option<String>,
    pub sunshine_text: Option<String>,
    pub icon: Option<String>, pub wind_max: Option<f64>, pub gust_max: Option<f64>,
    pub sunshine_min: Option<f64>, pub periods: Vec<FfiDayPeriod>,
    pub precip_q10: Option<f64>, pub precip_q90: Option<f64>,
    /// Native precipitation quantile range ("2,7 mm – 13,0 mm") when present.
    pub precip_range_text: Option<String>,
}

#[derive(uniffi::Record, Debug, Clone)]
pub struct FfiMetricTile {
    pub kind: FfiMetricKind, pub title: String, pub value: String,
    /// Secondary line ("Gusts 32 km/h", "Dew point 5 °C", "8 h 12 min").
    pub sub: Option<String>,
    pub raw: Option<f64>, pub tone_hex: Option<String>,
    /// Opaque mix intensity of `tone_hex` over the card surface (0..1).
    pub tone_alpha: Option<f32>,
}

#[derive(uniffi::Record, Debug, Clone)]
pub struct FfiCapabilities {
    pub station: bool, pub forecast_days: u8, pub radar: bool,
    pub rain_nowcast: bool, pub warnings: bool,
    pub warning_map: bool, pub civil_alerts: bool, pub storms: bool,
    pub lightning_map: bool,
    /// Radar, warning polygons or lightning: the map section is shown.
    pub has_map: bool,
    pub history: bool, pub report: bool, pub pollen: bool,
    pub biowetter: bool, pub fire_danger: bool,
    /// The provider's WMS serves raster map layers as PNG.
    pub map_layers: bool,
    /// River gauge data is available (PEGELONLINE, Germany).
    pub flood: bool,
    /// The outlook can be extended to 10 days from Open-Meteo (AT/DK,
    /// enabled by default).
    pub horizon_extend: bool,
}

impl From<regenschirm_core::provider::Capabilities> for FfiCapabilities {
    fn from(c: regenschirm_core::provider::Capabilities) -> Self {
        Self {
            station: c.station, forecast_days: c.forecast_days, radar: c.radar,
            rain_nowcast: c.rain_nowcast, warnings: c.warnings,
            warning_map: c.warning_map,
            civil_alerts: c.civil_alerts, storms: c.storms,
            lightning_map: c.lightning_map, has_map: c.has_map(),
            history: c.history,
            report: c.report, pollen: c.pollen, biowetter: c.biowetter,
            fire_danger: c.fire_danger, map_layers: c.map_layers, flood: c.flood,
            horizon_extend: c.horizon_extend,
        }
    }
}

#[derive(uniffi::Record, Debug, Clone)]
pub struct FfiSource { pub name: String, pub url: String }

#[derive(uniffi::Record, Debug, Clone)]
pub struct FfiDashboardSnapshot {
    pub place: String,
    pub automatic: bool,
    /// The place name is final (manual city or reverse-geocoded main place).
    pub place_resolved: bool,
    pub decimal_comma: bool,
    pub station: Option<String>,
    /// "Station name · 3,2 km · 52 m" (Linux hero format).
    pub station_text: Option<String>,
    pub condition: Option<String>,
    pub icon: Option<String>,
    pub timestamp: Option<String>,
    pub timestamp_text: Option<String>,
    pub temp_c: Option<f64>,
    pub feels_like_c: Option<f64>,
    /// Core-formatted strings ("21,5 °C") so frontends do not duplicate unit logic.
    pub temp_text: Option<String>,
    pub feels_like_text: Option<String>,
    pub today_min_text: Option<String>,
    pub today_max_text: Option<String>,
    pub wind_text: Option<String>,
    pub gust_text: Option<String>,
    pub sunrise: Option<String>,
    pub sunset: Option<String>,
    pub moon_phase: Option<String>,
    pub moon_illumination: Option<f64>,
    pub dew_point_c: Option<f64>,
    pub humidity: Option<f64>,
    pub pressure_hpa: Option<f64>,
    pub visibility_m: Option<f64>,
    pub cloud_cover: Option<f64>,
    pub precip_60_mm: Option<f64>,
    pub sunshine_60_min: Option<f64>,
    pub solar_60: Option<f64>,
    pub wind_kmh: Option<f64>,
    pub wind_dir: Option<f64>,
    pub gust_kmh: Option<f64>,
    pub uv_index: Option<f64>,
    pub aqi: Option<f64>,
    pub pollen_label: Option<String>,
    pub today_min: Option<f64>,
    pub today_max: Option<f64>,
    pub rain_nowcast: Option<String>,
    pub storm_nowcast: Option<String>,
    /// "dry" | "raining" | "starting" when radar covers the location.
    pub rain_kind: Option<String>,
    pub report_headline: Option<String>,
    pub report_issued: Option<String>,
    pub alerts: Vec<FfiAlert>,
    pub has_active_civil_alert: bool,
    pub capabilities: FfiCapabilities,
    /// The outlook tail after the national horizon came from Open-Meteo.
    pub outlook_extended: bool,
    /// One-line comparison of today's forecast with the 1991–2020 normal.
    pub climate_line: Option<String>,
    pub briefing: Option<FfiBriefing>,
    pub hourly: Vec<FfiHourlyRecord>,
    pub daily: Vec<FfiDailyRow>,
    pub tiles: Vec<FfiMetricTile>,
    pub pinned: Vec<FfiMetricTile>,
    pub sources: Vec<FfiSource>,
}

#[derive(uniffi::Record, Debug, Clone)]
pub struct FfiLabelValue { pub label: String, pub value: String }

#[derive(uniffi::Record, Debug, Clone)]
pub struct FfiScaleBand { pub range: String, pub meaning: String, pub tone_hex: Option<String> }

#[derive(uniffi::Record, Debug, Clone)]
pub struct FfiMetricDetailModel {
    pub kind: FfiMetricKind,
    pub title: String,
    pub value: String,
    pub current_rows: Vec<FfiLabelValue>,
    pub pollutants: Vec<FfiLabelValue>,
    pub dwd_uv_days: Vec<FfiLabelValue>,
    pub pollen_rows: Vec<FfiLabelValue>,
    pub pollen_kinds: Vec<String>,
    pub biowetter_today: String,
    pub biowetter_recomms: Vec<String>,
    pub biowetter_outlook: Vec<String>,
    pub fire_danger_days: Vec<FfiLabelValue>,
    pub description: String,
    pub scale_bands: Vec<FfiScaleBand>,
    pub good_to_know: String,
    pub source: String,
}

#[derive(uniffi::Record, Debug, Clone)]
pub struct FfiRadarOverlayImage {
    pub width: u32, pub height: u32,
    pub north: f64, pub south: f64, pub west: f64, pub east: f64,
    pub rgba: Vec<u8>,
}

#[derive(uniffi::Record, Debug, Clone)]
pub struct FfiMapLayerImage {
    pub png: Vec<u8>,
    pub north: f64, pub south: f64, pub west: f64, pub east: f64,
    pub attribution: String,
}

#[derive(uniffi::Record, Debug, Clone)]
pub struct FfiWarningPopup {
    pub event: String, pub severity: String, pub color_hex: String,
    pub headline: String, pub description: String,
    pub instruction: Option<String>, pub expires: Option<String>, pub validity: String,
}

#[derive(uniffi::Record, Debug, Clone)]
pub struct FfiStormGeoJson {
    pub polygons: String,
    pub points: String,
    /// Lightning forecast areas exist (DWD); false for DMI/FMI strike points.
    pub has_areas: bool,
}

#[derive(uniffi::Record, Debug, Clone)]
pub struct FfiSavedPlacePreview {
    pub name: String, pub lat: f64, pub lon: f64,
    pub icon: Option<String>, pub temp_c: Option<f64>, pub temp_text: Option<String>,
    pub has_warning: bool,
}

#[derive(uniffi::Record, Debug, Clone)]
pub struct FfiCompareDay {
    pub date: String, pub weekday: String, pub icon: Option<String>,
    pub tmin_text: Option<String>, pub tmax_text: Option<String>, pub precip_text: Option<String>,
}

#[derive(uniffi::Record, Debug, Clone)]
pub struct FfiPlaceComparison {
    pub name: String, pub lat: f64, pub lon: f64,
    pub temp_text: Option<String>, pub icon: Option<String>, pub condition: Option<String>,
    pub alert_count: u32,
    pub max_alert_severity: Option<String>,
    pub has_civil_alert: bool,
    pub days: Vec<FfiCompareDay>,
}

#[derive(uniffi::Record, Debug, Clone)]
pub struct FfiHistoryModel {
    pub rows: Vec<FfiDailyRow>,
    pub days_with_data: u32,
    pub avg_tmin: Option<f64>, pub avg_tmax: Option<f64>,
    pub avg_tmin_text: Option<String>, pub avg_tmax_text: Option<String>,
    pub min_temp: Option<f64>, pub max_temp: Option<f64>,
    pub rainy_days: u32, pub avg_precip_mm: f64, pub avg_precip_text: String,
    pub avg_sunshine_h: Option<f64>, pub avg_sunshine_text: Option<String>,
}

#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum FfiNotificationChannel { Warnings, CivilAlerts, Rain, Storms, Pollen, Aurora }

impl From<CoreChannel> for FfiNotificationChannel {
    fn from(c: CoreChannel) -> Self {
        match c {
            CoreChannel::Warnings => Self::Warnings,
            CoreChannel::CivilAlerts => Self::CivilAlerts,
            CoreChannel::Rain => Self::Rain,
            CoreChannel::Storms => Self::Storms,
            CoreChannel::Pollen => Self::Pollen,
            CoreChannel::Aurora => Self::Aurora,
        }
    }
}

#[derive(uniffi::Record, Debug, Clone)]
pub struct FfiNotificationEvent {
    pub channel: FfiNotificationChannel, pub id: String,
    pub title: String, pub body: String, pub high_priority: bool,
}

#[derive(uniffi::Record, Debug, Clone)]
pub struct FfiNotificationCheckResult {
    pub events: Vec<FfiNotificationEvent>,
    pub notified_alerts: Vec<String>,
    pub last_rain_notify: i64, pub last_storm_notify: i64,
    pub last_pollen_notify_date: String,
    pub last_aurora_notify: i64,
    /// True when an enabled feed failed, so WorkManager should retry later
    /// instead of treating the check as a quiet success.
    pub should_retry: bool,
}

#[derive(uniffi::Record, Debug, Clone)]
pub struct FfiRadarWidgetFrame {
    pub label: String,
    pub image: FfiRadarOverlayImage,
}

#[derive(uniffi::Record, Debug, Clone)]
pub struct FfiWidgetSnapshot {
    pub place: String,
    pub temp_c: Option<f64>,
    pub temp_text: String,
    pub icon: Option<String>,
    pub condition: String,
    pub today_min_c: Option<f64>,
    pub today_max_c: Option<f64>,
    pub today_min_text: Option<String>,
    pub today_max_text: Option<String>,
    pub wind_kmh: Option<f64>,
    pub gust_kmh: Option<f64>,
    pub wind_text: Option<String>,
    pub gust_text: Option<String>,
    pub warning: Option<String>,
    pub rain_nowcast: Option<String>,
    pub has_rain_nowcast: bool,
    pub storm_nowcast: Option<String>,
    pub rain_nowcast_short: Option<String>,
    pub storm_nowcast_short: Option<String>,
    pub next_hours: Vec<FfiHourlyRecord>,
    pub sunrise: Option<String>,
    pub sunset: Option<String>,
    pub sunrise_text: Option<String>,
    pub sunset_text: Option<String>,
    pub uv_index: Option<f64>,
    pub pollen_label: Option<String>,
    pub aqi: Option<f64>,
    pub has_active_civil_alert: bool,
    pub civil_alert_headline: Option<String>,
    pub next_24h: Vec<FfiHourlyRecord>,
    pub hourly_summary: String,
    pub daily: Vec<FfiDailyRow>,
    pub aqi_label: Option<String>,
    pub aqi_primary: Option<String>,
    pub aqi_tone_hex: Option<String>,
    pub radar_now: Option<FfiRadarOverlayImage>,
    /// Up to six frames (~15 min apart) for the animated homescreen radar.
    pub radar_frames: Vec<FfiRadarWidgetFrame>,
    /// Unix epoch when the current-conditions data was fetched (0 = unknown).
    pub current_saved_at: i64,
}

#[derive(uniffi::Record, Debug, Clone)]
pub struct FfiReport {
    pub region: String,
    pub area_name: String,
    pub office: String,
    pub issued: String,
    pub headline: String,
    pub synoptic: String,
    pub warn_short: String,
    pub warn_medium: String,
    pub forecasts: Vec<FfiLabelValue>,
    /// Preformatted plain text for the clipboard or a share sheet.
    pub share_text: String,
}

struct ClientState {
    cache: Cache,
    settings: AppSettings,
    units: Units,
    lat: Option<f64>,
    lon: Option<f64>,
    place: String,
    place_state: Option<String>,
    place_country: Option<String>,
    /// The place name was resolved (manual city or reverse geocode), so alerts
    /// must not overwrite it.
    place_resolved: bool,
    /// Reverse geocoding (Nominatim) contributed to the place name.
    used_nominatim: bool,
    automatic: bool,
    tz: String,
    current: Option<CurrentResponse>,
    /// When the served current data was really fetched/loaded (unlike
    /// `fetched["current"]`, a failed fetch's retry backoff never touches it).
    current_saved: Option<i64>,
    weather: Option<WeatherResponse>,
    alerts: Option<AlertsResponse>,
    radar: Option<RadarResponse>,
    storms: Option<StormData>,
    warning_map: Option<WarningMap>,
    air: Option<AirResponse>,
    uv: Option<Option<DwdUvReport>>,
    sun: Option<SunResponse>,
    pressure: Option<Analysis>,
    pollen: Option<Option<PollenReport>>,
    biowetter: Option<Option<regenschirm_core::biowetter::BiowetterReport>>,
    fire_danger: Option<Option<FireDangerReport>>,
    flood: Option<Option<FloodReport>>,
    report: Option<Option<DwdReport>>,
    aurora: Option<regenschirm_core::aurora::AuroraReport>,
    climate: Option<regenschirm_core::climate::Normals>,
    report_state: Option<String>,
    rain_samples: Option<Vec<(DateTime<FixedOffset>, i16)>>,
    radar_frames_state: Option<RadarFrames>,
    rain_nowcast_value: Option<Nowcast>,
    last_ip: Option<(f64, f64)>,
    used_ip: bool,
    fetched: HashMap<&'static str, i64>,
    /// Bumped on every location change. A result only applies if it is unchanged.
    generation: u64,
    /// Bumped by settings switches that alter what the forecast returns
    /// (horizon, confidence); radar checks its coverage directly.
    settings_generation: u64,
}

fn now_epoch() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn epoch_of(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Disk-cache contents for one place, loaded outside the state mutex so slow
/// storage never blocks other clients or the UI thread.
#[derive(Default)]
struct CachedBundle {
    current: Option<(CurrentResponse, i64)>,
    weather: Option<(WeatherResponse, i64)>,
    alerts: Option<(AlertsResponse, i64)>,
    air: Option<(AirResponse, i64)>,
    sun: Option<(SunResponse, i64)>,
    pressure: Option<(Analysis, i64)>,
    uv: Option<(Option<DwdUvReport>, i64)>,
    pollen: Option<(Option<PollenReport>, i64)>,
    aurora: Option<(regenschirm_core::aurora::AuroraReport, i64)>,
    place: Option<location::ResolvedPlace>,
}

fn load_bundle(
    cache: &Cache,
    lat: f64,
    lon: f64,
    lang: &str,
    automatic: bool,
    extend: bool,
    confidence: bool,
) -> CachedBundle {
    let max_age = MAX_AGE_SECS;
    let stamp = |saved: SystemTime| epoch_of(saved);
    CachedBundle {
        current: cache.load::<CurrentResponse>("current", lat, lon, max_age)
            .map(|(v, t)| (v, stamp(t))),
        weather: cache.load::<WeatherResponse>(&regenschirm_core::cache::weather_key(extend, confidence), lat, lon, max_age)
            .map(|(v, t)| (v, stamp(t))),
        alerts: regenschirm_core::provider::cached_alerts(cache, lat, lon, max_age)
            .map(|(v, t)| (v, stamp(t))),
        air: cache.load::<AirResponse>("air", lat, lon, max_age)
            .map(|(v, t)| (v, stamp(t))),
        sun: cache.load::<SunResponse>("sun", lat, lon, max_age)
            .map(|(v, t)| (v, stamp(t))),
        pressure: cache.load::<Analysis>("pressure", lat, lon, max_age)
            .map(|(v, t)| (v, stamp(t))),
        uv: cache.load::<Option<DwdUvReport>>("uv", lat, lon, max_age)
            .map(|(v, t)| (v, stamp(t))),
        pollen: cache.load::<Option<PollenReport>>("pollen", lat, lon, max_age)
            .map(|(v, t)| (v, stamp(t))),
        aurora: cache.load::<regenschirm_core::aurora::AuroraReport>("aurora", lat, lon, max_age)
            .map(|(v, t)| (v, stamp(t))),
        place: if automatic {
            location::load_cached_place(cache, lat, lon, lang)
        } else {
            None
        },
    }
}

fn resolved_lang(s: &AppSettings, system_language: &str) -> Lang {
    if s.language == "system" || s.language.is_empty() {
        Lang::from_code(system_language)
    } else {
        Lang::from_code(&s.language)
    }
}

fn effective_units(s: &AppSettings, system_language: &str, clock_12h: bool) -> Units {
    let comma = resolved_lang(s, system_language).uses_decimal_comma();
    Units::from_keys(&s.unit_temperature, &s.unit_wind, &s.unit_pressure,
        &s.unit_precipitation, &s.unit_visibility, comma, clock_12h)
}

fn apply_lang(s: &AppSettings, system_language: &str) -> Lang {
    // shortcut: the language is process-global, so a worker check can flip it
    // while a snapshot renders; upgrade to passing Lang through core if mixed
    // output during a language switch ever shows up.
    let lang = resolved_lang(s, system_language);
    set_lang(lang);
    lang
}

fn floor5(dt: DateTime<chrono::Local>) -> DateTime<chrono::Local> {
    let naive = dt.naive_local().with_second(0).unwrap().with_nanosecond(0).unwrap();
    let floored_min = (naive.minute() / 5) * 5;
    let naive = naive.with_minute(floored_min).unwrap();
    naive.and_local_timezone(dt.timezone()).single().unwrap_or(dt)
}

fn next48_records(s: &ClientState, now: DateTime<FixedOffset>) -> Vec<regenschirm_core::api::WeatherRecord> {
    s.weather.as_ref().map(|w| viewmodel::next_48(&w.weather, now)).unwrap_or_default()
}

/// Pick the "now" frame and up to `max_frames` future frames roughly 15
/// minutes apart (DWD delivers a 5-minute grid) for the animated radar widget.
fn select_widget_radar_indices(
    timestamps: &[String],
    now_utc: DateTime<Utc>,
    max_frames: usize,
) -> Vec<usize> {
    if timestamps.is_empty() || max_frames == 0 {
        return Vec::new();
    }
    let now_index = timestamps
        .iter()
        .rposition(|ts| api::parse_ts(ts).is_some_and(|t| t.with_timezone(&Utc) <= now_utc))
        .unwrap_or(0);
    let mut indices = vec![now_index];
    let mut next_pick = now_utc + chrono::Duration::minutes(12);
    for (index, ts) in timestamps.iter().enumerate().skip(now_index + 1) {
        if indices.len() >= max_frames {
            break;
        }
        let Some(parsed) = api::parse_ts(ts) else { continue };
        let parsed = parsed.with_timezone(&Utc);
        if parsed >= next_pick {
            indices.push(index);
            next_pick = parsed + chrono::Duration::minutes(12);
        }
    }
    indices
}

fn tone_hex(class: Option<&str>) -> Option<String> {
    class.and_then(Tone::from_class).map(|t| t.hex_color().to_string())
}

impl ClientState {
    fn loc(&self) -> Result<(f64, f64, String), FfiError> {
        let (Some(lat), Some(lon)) = (self.lat, self.lon) else {
            return Err(err("no location set".into()));
        };
        let tz = if self.tz.is_empty() { "Etc/UTC".to_string() } else { self.tz.clone() };
        Ok((lat, lon, tz))
    }

    fn still_at(&self, lat: f64, lon: f64) -> bool {
        self.lat == Some(lat) && self.lon == Some(lon)
    }

    fn still_at_gen(&self, lat: f64, lon: f64, generation: u64) -> bool {
        self.still_at(lat, lon) && self.generation == generation
    }

    fn mark_at(&mut self, key: &'static str, epoch: i64) {
        self.fetched.insert(key, epoch);
    }

    fn mark(&mut self, key: &'static str) {
        self.mark_at(key, now_epoch());
    }

    /// Push a failed fetch just inside its TTL so it retries after the short
    /// backoff instead of hammering an unavailable provider on every resume.
    fn mark_retry(&mut self, key: &'static str, ttl_secs: u64) {
        let epoch = ttl::retry_after(ttl_secs).map(epoch_of).unwrap_or_else(now_epoch);
        self.fetched.insert(key, epoch);
    }

    fn lang_code(&self) -> &'static str {
        regenschirm_core::i18n::lang().code()
    }

    fn apply_cached(&mut self, bundle: CachedBundle) {
        macro_rules! apply {
            ($name:literal, $field:ident, $value:expr, $saved:expr) => {
                if self.$field.is_none() {
                    self.$field = Some($value);
                    self.mark_at($name, $saved);
                }
            };
        }
        if let Some((value, saved)) = bundle.current {
            apply!("current", current, value, saved);
            self.current_saved = Some(saved);
        }
        if let Some((value, saved)) = bundle.weather {
            apply!("weather", weather, value, saved);
        }
        if let Some((value, saved)) = bundle.alerts {
            // Offline fallback: the cached DWD area name can stand in until the
            // reverse geocoder resolves the main place name.
            if self.automatic && self.place.is_empty() {
                if let Some(place) = ttl::place_from_alerts(true, &value) {
                    self.place = location::clean_area_name(&place);
                }
            }
            self.report_state = value.location.as_ref().and_then(|l| l.state.clone());
            if self.alerts.is_none() {
                self.alerts = Some(value);
                self.mark_at("alerts", saved);
            }
        }
        if let Some((value, saved)) = bundle.air {
            apply!("air", air, value, saved);
        }
        if let Some((value, saved)) = bundle.sun {
            apply!("sun", sun, value, saved);
        }
        if let Some((value, saved)) = bundle.pressure {
            apply!("pressure", pressure, value, saved);
        }
        if let Some((value, saved)) = bundle.uv {
            apply!("uv", uv, value, saved);
        }
        if let Some((value, saved)) = bundle.pollen {
            apply!("pollen", pollen, value, saved);
        }
        if let Some((value, saved)) = bundle.aurora {
            apply!("aurora", aurora, value, saved);
        }
        if let Some(place) = bundle.place {
            if self.automatic {
                self.place = place.city;
                self.place_state = place.state;
                self.place_country = place.country;
                self.place_resolved = true;
                self.used_nominatim = true;
            }
        }
    }

    /// Calendar day at the forecast place: the date (in its own offset) of the
    /// newest forecast record at/before now, else of the oldest record (a
    /// provider whose first step lies in the future). Daily-only answers use
    /// their provider-supplied rows instead of requiring hourly records.
    fn place_today(&self) -> Option<chrono::NaiveDate> {
        let w = self.weather.as_ref()?;
        let now = Utc::now();
        let parsed = |r: &api::WeatherRecord| api::parse_ts(&r.timestamp);
        if let Some(ts) = w.weather.iter()
            .filter_map(parsed)
            .filter(|ts| ts.with_timezone(&Utc) <= now)
            .max_by_key(|ts| ts.with_timezone(&Utc))
            .or_else(|| w.weather.iter().filter_map(parsed).min_by_key(|ts| ts.with_timezone(&Utc)))
        {
            return Some(ts.date_naive());
        }
        let (lat, lon) = (self.lat?, self.lon?);
        let today = regenschirm_core::provider::local_date(lat, lon, now);
        let dates = || w.daily.iter()
            .filter_map(|d| chrono::NaiveDate::parse_from_str(&d.date, "%Y-%m-%d").ok());
        dates().filter(|d| *d <= today).max().or_else(|| dates().min())
    }

    fn today_range(&self) -> (Option<f64>, Option<f64>) {
        let Some(w) = &self.weather else { return (None, None) };
        let Some(today) = self.place_today() else { return (None, None) };
        match daily::days_for(w).into_iter().find(|d| d.date == today) {
            Some(d) => (d.tmin, d.tmax),
            None => (None, None),
        }
    }

    fn rain_nowcast(&self) -> Option<Nowcast> {
        if let Some(nc) = self.rain_nowcast_value {
            return Some(nc);
        }
        self.rain_samples
            .as_ref()
            .and_then(|samples| radar::nowcast_from_samples(samples.clone(), Utc::now()))
    }

    fn storm_nowcast(&self) -> Option<regenschirm_core::storms::StormNowcast> {
        let (lat, lon) = (self.lat?, self.lon?);
        let offset = *chrono::Local::now().offset();
        self.storms.as_ref().and_then(|d| d.nowcast(lat, lon, Utc::now(), offset))
    }

    /// (value, raw, tone class) for one tile kind; `None` value = tile absent.
    fn tile_value(&self, kind: MetricKind) -> (Option<String>, Option<f64>, Option<String>) {
        let u = &self.units;
        let cur = self.current.as_ref().map(|c| &c.weather);
        match kind {
            MetricKind::Wind => cur.and_then(|w| w.wind_speed_10).map(|v| {
                let text = match cur.and_then(|w| w.wind_direction_10) {
                    Some(d) => format!("{} {}", units::direction(d), u.wind(v)),
                    None => u.wind(v),
                };
                (text, Some(v), tone::wind(v).map(str::to_string))
            }),
            MetricKind::Humidity => cur.and_then(|w| w.relative_humidity).map(|v| (u.percent(v), Some(v), tone::humidity(v).map(str::to_string))),
            MetricKind::Pressure => cur.and_then(|w| w.pressure_msl).map(|v| {
                let t = match self.pressure.as_ref().map(|p| p.influence) {
                    Some(Influence::High) => Some(tone::BLUE),
                    Some(Influence::Low) => Some(tone::RED),
                    _ => None,
                };
                (u.pressure(v), Some(v), t.map(str::to_string))
            }),
            MetricKind::Visibility => cur.and_then(|w| w.visibility).map(|v| (u.visibility(v), Some(v), tone::visibility(v).map(str::to_string))),
            MetricKind::CloudCover => cur.and_then(|w| w.cloud_cover)
                .map(|v| (u.percent(v), Some(v), tone::cloud_cover(v))),
            MetricKind::Precipitation => cur.and_then(|w| w.precipitation_60).map(|v| (u.precip(v), Some(v), tone::precipitation(v).map(str::to_string))),
            MetricKind::Sunshine => cur.and_then(|w| w.sunshine_60).map(|v| (u.minutes(v), Some(v), tone::sunshine(v).map(str::to_string))),
            MetricKind::Sun => self.sun.as_ref()
                .filter(|s| s.sunrise.is_some() || s.sunset.is_some())
                .map(|s| {
                    let clock = |ts: &Option<String>| {
                        ts.as_deref().and_then(|t| api::parse_ts(t)).map(|t| u.clock(&t))
                    };
                    let sr = clock(&s.sunrise);
                    let ss = clock(&s.sunset);
                    let value = match (&sr, &ss) {
                        (Some(a), Some(b)) => format!("↑ {a} · ↓ {b}"),
                        (Some(a), None) => format!("↑ {a}"),
                        (None, Some(b)) => format!("↓ {b}"),
                        (None, None) => "–".into(),
                    };
                    (value, s.day_length.map(|d| d as f64), Some(tone::sun(sun::is_daytime(s, Utc::now())).to_string()))
                }),
            MetricKind::AirQuality => self.air.as_ref().and_then(|a| a.current.european_aqi).map(|v| {
                let level = AqiLevel::from_aqi(v);
                (format!("{} · {}", u.number(v, 0), tr(level.key())), Some(v), Some(tone::aqi(level).to_string()))
            }),
            MetricKind::UvIndex => {
                let today = self.place_today().unwrap_or_else(|| chrono::Local::now().date_naive());
                let dwd_peak = self.uv.as_ref().and_then(|o| o.as_ref())
                    .and_then(|r| r.for_date(today)).map(|(t, _, _)| t);
                let om_peak = self.air.as_ref().and_then(|a| a.today_uv_peak())
                    .map(|(v, _)| v.round().clamp(0.0, 20.0) as u8);
                let peak = dwd_peak.or(om_peak);
                if let Some(v) = self.air.as_ref().and_then(|a| a.current.uv_index).map(|v| v.round()) {
                    let lvl = regenschirm_core::air::UvLevel::from_index(v);
                    Some((format!("{} · {}", u.number(v, 0), tr(lvl.key())), Some(v), Some(tone::uv(lvl).to_string())))
                } else {
                    peak.map(|p| {
                        let v = p as f64;
                        let lvl = regenschirm_core::air::UvLevel::from_index(v);
                        (format!("{} {} · {}", tr("Max"), p, tr(lvl.key())), Some(v), Some(tone::uv(lvl).to_string()))
                    })
                }
            }
            MetricKind::Moon => self.sun.as_ref()
                .filter(|s| s.moon_phase.is_some() || s.moon_illumination.is_some())
                .map(|s| {
                    let phase = s.moon_phase.as_deref().unwrap_or("");
                    let label = match phase {
                        "Full Moon" => tr("Full moon"),
                        "New Moon" => tr("New moon"),
                        "Waxing Crescent" | "Waning Crescent" => tr("Crescent"),
                        "First Quarter" | "Last Quarter" => tr("Quarter"),
                        "Waxing Gibbous" | "Waning Gibbous" => tr("Gibbous"),
                        _ => tr("Unknown"),
                    };
                    (label, s.moon_illumination, None)
                }),
            MetricKind::Pollen => {
                let selected = PollenKind::from_keys(&self.settings.pollen_filter);
                self.pollen.as_ref().and_then(|o| o.as_ref()).map(|r| {
                    match r.highest_today_filtered(&selected) {
                        Some((kind, level)) => (
                            format!("{} · {}", kind.label(), level.label()),
                            Some(level as i32 as f64),
                            tone::pollen(level).map(str::to_string),
                        ),
                        None if r.has_today_data_filtered(&selected) => (tr("No load"), None, None),
                        None => (tr("No data"), None, None),
                    }
                })
            }
            MetricKind::Biowetter => {
                let now = chrono::Local::now();
                self.biowetter.as_ref().and_then(|o| o.as_ref())
                    .and_then(|r| r.highest_for(now.date_naive(), now.hour()))
                    .map(|(e, level)| (
                        format!(
                            "{} · {}",
                            regenschirm_core::biowetter::tile_effect_name(&e.name),
                            level.label(),
                        ),
                        Some(level as i32 as f64),
                        tone::biowetter(level).map(str::to_string),
                    ))
            }
            MetricKind::FireDanger => {
                let today = chrono::Local::now().date_naive();
                self.fire_danger.as_ref().and_then(|o| o.as_ref())
                    .and_then(|r| r.today(today)).filter(|l| *l >= 3)
                    .map(|v| (format!("{} · {}", v, fire_danger::level_label(v)), Some(v as f64), tone::fire_danger(v).map(str::to_string)))
            }
            MetricKind::Flood => self.flood.as_ref().and_then(|o| o.as_ref())
                .map(|r| (r.format_level(u), Some(r.level), None)),
            MetricKind::Aurora => self.aurora.as_ref().filter(|r| r.relevant())
                .map(|r| (u.percent(r.score as f64), Some(r.score as f64),
                    tone::aurora(r.score).map(str::to_string))),
        }.map(|(v, r, t)| (Some(v), r, t)).unwrap_or((None, None, None))
    }

    /// Secondary line under a tile value, mirroring the Linux bento cards.
    fn tile_sub(&self, kind: MetricKind) -> Option<String> {
        let u = &self.units;
        let cur = self.current.as_ref().map(|c| &c.weather);
        match kind {
            MetricKind::Wind => cur.and_then(|w| w.wind_gust_speed_10)
                .map(|g| format!("{} {}", tr("Gusts"), u.wind(g))),
            MetricKind::Humidity => cur.and_then(|w| w.dew_point)
                .map(|d| format!("{} {}", tr("Dew point"), u.temperature(d))),
            MetricKind::Pressure => self.pressure.as_ref().and_then(|p| {
                let infl = match p.influence {
                    Influence::High => Some(tr("High pressure")),
                    Influence::Low => Some(tr("Low pressure")),
                    Influence::Neutral => None,
                };
                let trend = match p.trend {
                    pressure::Trend::Rising => Some("↗"),
                    pressure::Trend::Falling => Some("↘"),
                    pressure::Trend::Steady => Some("→"),
                    pressure::Trend::Unknown => None,
                };
                match (infl, trend) {
                    (Some(a), Some(arrow)) => Some(format!("{a} {arrow}")),
                    (Some(a), None) => Some(a),
                    (None, Some(arrow)) => {
                        let label = match p.trend {
                            pressure::Trend::Rising => tr("Rising"),
                            pressure::Trend::Falling => tr("Falling"),
                            pressure::Trend::Steady => tr("Steady"),
                            pressure::Trend::Unknown => String::new(),
                        };
                        Some(format!("{label} {arrow}"))
                    }
                    (None, None) => None,
                }
            }),
            MetricKind::UvIndex => {
                let today = self.place_today().unwrap_or_else(|| chrono::Local::now().date_naive());
                let om_peak = self.air.as_ref().and_then(|a| a.today_uv_peak());
                let peak_time = om_peak.as_ref().map(|(_, t)| units::format_hhmm(t, u.clock_12h));
                let peak_val = self.uv.as_ref().and_then(|o| o.as_ref())
                    .and_then(|r| r.for_date(today)).map(|(t, _, _)| t)
                    .or_else(|| om_peak.as_ref().map(|(v, _)| v.round().clamp(0.0, 20.0) as u8));
                let cur_uv = self.air.as_ref().and_then(|a| a.current.uv_index).map(|v| v.round());
                match (cur_uv, peak_val, peak_time) {
                    (Some(v), Some(p), Some(t)) if (p as f64) > v && p >= 1 =>
                        Some(format!("{} {} ({})", tr("Max"), p, t)),
                    (Some(v), Some(p), None) if (p as f64) > v && p >= 1 =>
                        Some(format!("{} {}", tr("Max"), p)),
                    (None, Some(p), Some(t)) if p >= 1 => Some(t),
                    _ => None,
                }
            }
            MetricKind::Precipitation => cur.and_then(|w| w.precipitation_60)
                .map(regenschirm_core::viewmodel::precipitation_label),
            MetricKind::Sunshine => cur.and_then(|w| w.sunshine_60)
                .map(regenschirm_core::viewmodel::sunshine_label),
            MetricKind::Visibility => cur.and_then(|w| w.visibility)
                .map(regenschirm_core::viewmodel::visibility_label),
            MetricKind::CloudCover => cur.and_then(|w| w.cloud_cover)
                .map(regenschirm_core::viewmodel::cloud_cover_label),
            MetricKind::Sun => self.sun.as_ref().and_then(|s| s.day_length).map(units::duration),
            MetricKind::Moon => self.sun.as_ref().map(|s| {
                let phase = s.moon_phase.as_deref().unwrap_or("");
                let arrow = if phase.is_empty() || phase == "Full Moon" || phase == "New Moon" {
                    ""
                } else if sun::is_waxing(phase) {
                    " ↑"
                } else {
                    " ↓"
                };
                match s.moon_illumination {
                    Some(v) => format!("{} %{}", u.number(v, 1), arrow),
                    None => "–".into(),
                }
            }),
            MetricKind::Aurora => self.aurora.as_ref().filter(|r| r.relevant()).and_then(|r| {
                r.kp_now
                    .map(|k| format!("Kp {:.1}", k))
                    .or_else(|| r.probability.map(|p| u.percent(p)))
            }),
            _ => None,
        }
    }

    fn tiles(&self) -> Vec<FfiMetricTile> {
        MetricKind::ALL.iter().filter(|k| !self.settings.hidden_tiles.contains(&k.as_key().to_string()))
            .filter_map(|&kind| {
                let (value, raw, class) = self.tile_value(kind);
                value.map(|v| {
                    let (tone_hex, tone_alpha) = if kind == MetricKind::CloudCover {
                        (raw.map(|p| tone::cloud_tint_hex(p)), Some(0.18f32))
                    } else {
                        let tone = class.as_deref().and_then(Tone::from_class);
                        (tone.map(|t| t.hex_color().to_string()), tone.map(|t| t.tint_alpha()))
                    };
                    FfiMetricTile {
                        kind: kind.into(), title: kind.title(), value: v,
                        sub: self.tile_sub(kind), raw,
                        tone_hex, tone_alpha,
                    }
                })
            }).collect()
    }

    fn snapshot_inner(&self) -> FfiDashboardSnapshot {
        let u = &self.units;
        let cur = self.current.as_ref();
        let w = cur.map(|c| &c.weather);
        let (tmin, tmax) = self.today_range();
        let rain = self.rain_nowcast();
        let storm = self.storm_nowcast();
        let de = regenschirm_core::i18n::lang().is_german();
        let now_utc = Utc::now();
        let has_active_civil_alert = self
            .alerts
            .as_ref()
            .is_some_and(|resp| alerts::has_active_civil_alert(resp, now_utc));
        let alerts = self.alerts.as_ref().map(|resp| {
            alerts::grouped_visible_alerts(resp, now_utc, u).into_iter().map(|a| {
                let (r, g, b) = regenschirm_core::alerts::severity_color(a.severity.as_deref());
                let share_text = alerts::format_share_text(&a, u, de);
                FfiAlert {
                    id: a.id, severity: a.severity.clone(), event: a.event(de),
                    headline: a.headline(de), description: a.description(de),
                    instruction: a.instruction(de), onset: a.onset.clone(), expires: a.expires.clone(),
                    color_hex: format!("#{:02x}{:02x}{:02x}", (r * 255.0).round() as u8, (g * 255.0).round() as u8, (b * 255.0).round() as u8),
                    validity: regenschirm_core::alerts::alert_validity_text_at(&a, u, now_utc),
                    source: a.source.into(),
                    source_label: alerts::alert_source_label(&a),
                    is_civil: alerts::is_civil(&a),
                    area_desc: a.area_desc.clone(),
                    sender_name: a.sender_name.clone(),
                    url: a.url.clone(),
                    is_cancel: a.is_cancel,
                    share_text,
                }
            }).collect()
        }).unwrap_or_default();
        let now_fixed = chrono::Local::now().fixed_offset();
        let hourly = self.weather.as_ref().map(|resp| {
            let mut by_epoch: HashMap<i64, (f64, f64)> = HashMap::new();
            let mut by_text: HashMap<&str, (f64, f64)> = HashMap::new();
            if self.settings.confidence_band {
                for p in &resp.confidence {
                    by_text.insert(p.timestamp.as_str(), (p.p10, p.p90));
                    if let Some(ts) = api::parse_ts(&p.timestamp) {
                        by_epoch.insert(ts.timestamp(), (p.p10, p.p90));
                    }
                }
            }
            viewmodel::next_48(&resp.weather, now_fixed).iter().map(|r| {
                let band = api::parse_ts(&r.timestamp)
                    .and_then(|ts| by_epoch.get(&ts.timestamp()).copied())
                    .or_else(|| by_text.get(r.timestamp.as_str()).copied());
                FfiHourlyRecord {
                    timestamp: r.timestamp.clone(),
                    time_text: api::parse_ts(&r.timestamp).map(|ts| u.clock(&ts)).unwrap_or_else(|| r.timestamp.clone()),
                    temp_text: r.temperature.map(|t| u.temperature(t)),
                    summary: viewmodel::hour_summary(r, u),
                    temp_c: r.temperature,
                    precip_mm: r.precipitation, precip_prob: r.precipitation_probability,
                    humidity: r.relative_humidity, wind_kmh: r.wind_speed, wind_dir: r.wind_direction,
                    gust_kmh: r.wind_gust_speed, icon: r.icon.clone(), condition: r.condition.clone(),
                    solar: r.solar, sunshine_min: r.sunshine,
                    temp_p10_c: band.map(|b| b.0), temp_p90_c: band.map(|b| b.1),
                    precip_text: r.precipitation.map(|v| u.precip(v)),
                    wind_text: r.wind_speed.map(|v| u.wind(v)),
                    wind_dir_text: r.wind_direction.map(units::direction),
                }
            }).collect()
        }).unwrap_or_default();
        let daily_rows = self.weather.as_ref().map(|resp| {
            daily::days_for(resp).iter().map(|d| FfiDailyRow {
                date: d.date.to_string(), weekday: viewmodel::weekday_short(d.date.weekday()),
                tmin: d.tmin, tmax: d.tmax, precip_sum: d.precip_sum, prob_max: d.prob_max,
                tmin_text: d.tmin.map(|v| u.temperature(v)),
                tmax_text: d.tmax.map(|v| u.temperature(v)),
                precip_text: if d.precip_known { u.precip(d.precip_sum) } else { "–".into() },
                wind_text: d.wind_max.map(|v| u.wind(v)),
                gust_text: d.gust_max.map(|v| u.wind(v)),
                sunshine_text: d.sunshine_min.map(|m| format!("{} h", u.number(m / 60.0, 1))),
                icon: d.icon.clone(), wind_max: d.wind_max, gust_max: d.gust_max,
                sunshine_min: d.sunshine_min,
                precip_q10: d.precip_q10, precip_q90: d.precip_q90,
                precip_range_text: d
                    .precip_q10
                    .zip(d.precip_q90)
                    .filter(|(_, hi)| *hi > 0.0)
                    .map(|(lo, hi)| format!("{} – {}", u.precip(lo), u.precip(hi))),
                periods: d.periods.iter().map(|p| match p {
                    Some(p) => FfiDayPeriod { temp_max: p.temp_max, precip_sum: p.precip_sum,
                        temp_text: p.temp_max.map(|v| u.temperature(v)),
                        precip_text: if p.precip_known { u.precip(p.precip_sum) } else { "–".into() },
                        kind: p.precip_kind.map(|k| match k {
                            daily::PrecipKind::Rain => "rain".into(), daily::PrecipKind::Sleet => "sleet".into(),
                            daily::PrecipKind::Snow => "snow".into(), daily::PrecipKind::Hail => "hail".into(),
                        }), icon: p.icon.clone() },
                    None => FfiDayPeriod { temp_max: None, precip_sum: 0.0,
                        temp_text: None, precip_text: u.precip(0.0), kind: None, icon: None },
                }).collect(),
            }).collect()
        }).unwrap_or_default();
        let tiles = self.tiles();
        let pinned_keys = &self.settings.pinned_tiles;
        let pinned: Vec<FfiMetricTile> = tiles.iter()
            .filter(|t| {
                let kind: MetricKind = t.kind.into();
                pinned_keys.iter().any(|k| k == kind.as_key())
            })
            .take(4)
            .cloned()
            .map(|mut t| {
                if t.kind == FfiMetricKind::Moon {
                    if let Some(sub) = t.sub.clone() {
                        t.value = sub;
                    }
                }
                t
            })
            .collect();
        let climate_line = self.climate.as_ref().and_then(|normals| {
            let resp = self.weather.as_ref()?;
            let days = daily::days_for(resp);
            let first = days.first()?;
            let mean = first.tmin.zip(first.tmax).map(|(lo, hi)| (lo + hi) / 2.0)?;
            regenschirm_core::climate::comparison_line(normals, first.date, mean, u)
        });
        let report_ref = self.report.as_ref().and_then(|o| o.as_ref());
        let today = self.place_today().unwrap_or_else(|| chrono::Local::now().date_naive());
        let uv_index = self.uv.as_ref().and_then(|o| o.as_ref())
            .and_then(|r| r.for_date(today))
            .map(|(t, _, _)| t as f64)
            .or_else(|| self.air.as_ref().and_then(|a| a.current.uv_index));
        let briefing = viewmodel::briefing(&viewmodel::BriefingInputs {
            alerts: self.alerts.as_ref(),
            storm: storm.as_ref(),
            rain: rain.as_ref(),
            gust_kmh: w.and_then(|w| w.wind_gust_speed_10),
            uv_index,
            pollen: self.pollen.as_ref().and_then(|o| o.as_ref()),
            pollen_filter: &self.settings.pollen_filter,
            aqi: self.air.as_ref().and_then(|a| a.current.european_aqi),
            report_headline: report_ref.map(|r| r.headline.as_str()),
            now: now_utc,
            units: u,
        }).map(FfiBriefing::from);
        let (pollen_label, _, _) = self.tile_value(MetricKind::Pollen);
        let state_hint = self.place_state.as_deref().or(self.report_state.as_deref());
        let place = location::format_place(
            &self.place,
            state_hint,
            self.place_country.as_deref(),
            self.settings.show_state,
            self.settings.show_country,
        );
        let mut capabilities: FfiCapabilities = self.lat.zip(self.lon)
            .map(|(la, lo)| regenschirm_core::provider::capabilities_for(la, lo).into())
            .unwrap_or_else(|| regenschirm_core::provider::capabilities(regenschirm_core::provider::ProviderId::Dwd).into());
        // A warning-polygons-only map appears once polygons exist; MeteoAlarm
        // members without polygon geometry stay list-only.
        if capabilities.warning_map && !capabilities.radar && !capabilities.lightning_map {
            capabilities.has_map = self.warning_map.as_ref().is_some_and(|map| !map.is_empty());
        }
        let map_visible = capabilities.has_map;
        FfiDashboardSnapshot {
            place,
            automatic: self.automatic,
            place_resolved: self.place_resolved,
            decimal_comma: u.comma,
            station: cur.and_then(|c| c.primary_source()).and_then(|s| s.station_name.clone()),
            station_text: cur.and_then(|c| {
                let src = c.primary_source()?;
                let name = src.station_name.as_deref().filter(|s| !s.is_empty())?;
                let mut parts = vec![tr_fmt("Station {name}", &[("name", name)])];
                if let Some(dist_m) = src.distance.filter(|d| d.is_finite() && *d >= 0.0) {
                    parts.push(format!("{} km", u.number(dist_m / 1000.0, 1)));
                }
                if let Some(h) = src.height.filter(|h| h.is_finite()) {
                    parts.push(format!("{} m", u.number(h, 0)));
                }
                Some(parts.join(" · "))
            }),
            condition: w.and_then(|w| w.condition.clone()),
            icon: w.and_then(|w| w.icon.clone()),
            timestamp: w.map(|w| w.timestamp.clone()),
            timestamp_text: w.and_then(|w| api::parse_ts(&w.timestamp)).map(|ts| u.clock(&ts)),
            temp_c: w.and_then(|w| w.temperature),
            feels_like_c: w.and_then(|w| w.temperature).map(|t| units::apparent_temperature(
                t, w.and_then(|w| w.relative_humidity), w.and_then(|w| w.wind_speed_10))),
            temp_text: w.and_then(|w| w.temperature).map(|v| u.temperature(v)),
            feels_like_text: w.and_then(|w| w.temperature).map(|t| u.temperature(units::apparent_temperature(
                t, w.and_then(|w| w.relative_humidity), w.and_then(|w| w.wind_speed_10)))),
            today_min_text: tmin.map(|v| u.temperature(v)),
            today_max_text: tmax.map(|v| u.temperature(v)),
            wind_text: w.and_then(|w| w.wind_speed_10).map(|v| u.wind(v)),
            sunrise: self.sun.as_ref().and_then(|s| s.sunrise.clone()),
            sunset: self.sun.as_ref().and_then(|s| s.sunset.clone()),
            moon_phase: self.sun.as_ref().and_then(|s| s.moon_phase.clone()),
            moon_illumination: self.sun.as_ref().and_then(|s| s.moon_illumination),
            gust_text: w.and_then(|w| w.wind_gust_speed_10).map(|v| u.wind(v)),
            dew_point_c: w.and_then(|w| w.dew_point),
            humidity: w.and_then(|w| w.relative_humidity),
            pressure_hpa: w.and_then(|w| w.pressure_msl),
            visibility_m: w.and_then(|w| w.visibility),
            cloud_cover: w.and_then(|w| w.cloud_cover),
            precip_60_mm: w.and_then(|w| w.precipitation_60),
            sunshine_60_min: w.and_then(|w| w.sunshine_60),
            solar_60: w.and_then(|w| w.solar_60),
            wind_kmh: w.and_then(|w| w.wind_speed_10),
            wind_dir: w.and_then(|w| w.wind_direction_10),
            gust_kmh: w.and_then(|w| w.wind_gust_speed_10),
            uv_index,
            aqi: self.air.as_ref().and_then(|a| a.current.european_aqi),
            pollen_label,
            today_min: tmin,
            today_max: tmax,
            rain_nowcast: viewmodel::nowcast_text(rain.as_ref(), u),
            storm_nowcast: viewmodel::storm_nowcast_text(storm.as_ref(), u),
            rain_kind: rain.map(|n| match n {
                Nowcast::Dry => "dry".into(), Nowcast::Raining { .. } => "raining".into(),
                Nowcast::Starting { .. } => "starting".into(),
            }),
            report_headline: report_ref.map(|r| r.headline.clone()),
            report_issued: report_ref.map(|r| r.issued.clone()),
            alerts, hourly, daily: daily_rows, tiles, pinned,
            has_active_civil_alert,
            capabilities,
            outlook_extended: self.weather.as_ref().is_some_and(|w| w.days4_10_open_meteo),
            climate_line: climate_line.clone(),
            briefing,
            sources: {
                let id = self.lat.zip(self.lon)
                    .map(|(la, lo)| regenschirm_core::provider::resolve(la, lo));
                let used = regenschirm_core::provider::UsedSources {
                    air: self.air.is_some(),
                    pressure: self.pressure.is_some(),
                    sun: self.sun.is_some(),
                    alerts: self.alerts.is_some(),
                    civil_failed: self.alerts.as_ref().is_some_and(|a| a.civil_failed),
                    // A manually picked city comes from Nominatim; SMHI's VMA
                    // filter reverse-geocodes the county through it too.
                    nominatim: !self.automatic
                        || self.used_nominatim
                        || (id == Some(regenschirm_core::provider::ProviderId::Smhi)
                            && self.alerts.is_some()),
                    ip_location: self.used_ip,
                    fallback: self.current.as_ref().is_some_and(|c| c.fallback)
                        || self.weather.as_ref().is_some_and(|w| w.fallback),
                    map: map_visible,
                    horizon_extend: self.weather.as_ref().is_some_and(|w| w.days4_10_open_meteo),
                    flood: self.flood.as_ref().is_some_and(|o| o.is_some()),
                    flood_source: if self.flood.as_ref().is_some_and(|o| o.is_some()) {
                        self.lat.zip(self.lon).and_then(|(la, lo)| {
                            regenschirm_core::flood::attribution_for(la, lo)
                        })
                    } else {
                        None
                    },
                    hourly_open_meteo: self.weather.as_ref().is_some_and(|w| w.hourly_open_meteo),
                    aurora: self.aurora.as_ref().is_some_and(|r| r.relevant()),
                    confidence: self.settings.confidence_band
                        && self.weather.as_ref().is_some_and(|w| w.confidence_open_meteo && !w.confidence.is_empty()),
                    climate: climate_line.is_some(),
                };
                regenschirm_core::provider::active_attribution(id, used)
                    .into_iter()
                    .map(|(name, url)| FfiSource {
                        name: name.to_string(), url: url.to_string(),
                    })
                    .collect()
            },
        }
    }
}

#[derive(uniffi::Object)]
pub struct RegenschirmClient {
    state: Mutex<ClientState>,
    clock_12h: AtomicBool,
}

impl RegenschirmClient {
    fn with_state<R>(&self, f: impl FnOnce(&mut ClientState) -> R) -> R {
        // Recover from a poisoned mutex: one panic must not brick the client.
        f(&mut self.state.lock().unwrap_or_else(|e| e.into_inner()))
    }
    fn loc(&self) -> Result<(f64, f64, String), FfiError> {
        self.with_state(|s| s.loc())
    }
    fn loc_gen(&self) -> Result<(f64, f64, String, u64), FfiError> {
        self.with_state(|s| {
            let (lat, lon, tz) = s.loc()?;
            Ok((lat, lon, tz, s.generation))
        })
    }

    fn mark_failed(&self, lat: f64, lon: f64, generation: u64, key: &'static str, ttl_secs: u64) {
        self.with_state(|s| {
            if s.still_at_gen(lat, lon, generation) {
                s.mark_retry(key, ttl_secs);
            }
        });
    }

    /// Store a fetched value under the lock and save it to disk outside it.
    fn finish_cached<T>(
        &self,
        lat: f64,
        lon: f64,
        generation: u64,
        valid: impl FnOnce(&ClientState) -> bool,
        key: &'static str,
        ttl_secs: u64,
        result: Result<T, String>,
        apply: impl FnOnce(&mut ClientState, &T),
        save: impl FnOnce(&T),
    ) -> Result<(), FfiError> {
        let value = match result {
            Ok(value) => value,
            Err(e) => {
                self.mark_failed(lat, lon, generation, key, ttl_secs);
                return Err(err(e));
            }
        };
        let keep = self.with_state(|s| {
            if s.still_at_gen(lat, lon, generation) && valid(s) {
                apply(s, &value);
                s.mark(key);
                true
            } else {
                false
            }
        });
        if keep {
            save(&value);
        }
        Ok(())
    }
}

#[uniffi::export]
impl RegenschirmClient {
    #[uniffi::constructor]
    pub fn new(cache_dir: String) -> Arc<Self> {
        let cache = Cache::new(PathBuf::from(cache_dir));
        // Prune once per process: background workers and every widget build a
        // client, and a full cache scan on each of them is wasted work.
        static CACHE_PRUNED: std::sync::atomic::AtomicBool =
            std::sync::atomic::AtomicBool::new(false);
        if !CACHE_PRUNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            let prune_cache = cache.clone();
            std::thread::spawn(move || prune_cache.prune());
        }
        Arc::new(Self {
            state: Mutex::new(ClientState {
                cache,
                settings: AppSettings::default(),
                units: effective_units(&AppSettings::default(), "en", false),
                lat: None, lon: None, place: String::new(),
                place_state: None, place_country: None,
                place_resolved: true, used_nominatim: false,
                automatic: true, tz: String::new(),
                current: None, current_saved: None, weather: None, alerts: None, radar: None, storms: None,
                warning_map: None, air: None, uv: None, sun: None, pressure: None,
                pollen: None, biowetter: None, fire_danger: None, flood: None, report: None,
                aurora: None, climate: None,
                report_state: None, rain_samples: None,
                radar_frames_state: None, rain_nowcast_value: None,
                last_ip: None, used_ip: false,
                fetched: HashMap::new(),
                generation: 0,
                settings_generation: 0,
            }),
            clock_12h: AtomicBool::new(false),
        })
    }

    pub fn update_settings(&self, settings: FfiAppSettings, system_language: String, clock_12h: bool) {
        let settings: AppSettings = settings.into();
        self.clock_12h.store(clock_12h, Ordering::Relaxed);
        let new_units = effective_units(&settings, &system_language, clock_12h);
        self.with_state(|s| {
            let previous_lang = regenschirm_core::i18n::lang();
            let lang_changed = apply_lang(&settings, &system_language) != previous_lang;
            let horizon_changed = s.settings.horizon_extend != settings.horizon_extend;
            let confidence_changed = s.settings.confidence_band != settings.confidence_band;
            // A language switch changes the localized place name (e.g. München/Munich).
            if s.automatic && (lang_changed || s.units.comma != new_units.comma) {
                s.place_resolved = false;
                s.fetched.remove("place");
            }
            s.units = new_units;
            s.settings = settings;
            // In-flight forecast fetches captured the old settings: drop their
            // results. Location-scoped fetches stay valid; radar checks its
            // coverage itself.
            if horizon_changed || confidence_changed {
                s.settings_generation += 1;
            }
            // The next refresh must follow the switch instead of serving the
            // cached forecast for up to a full weather TTL.
            if horizon_changed || confidence_changed {
                s.fetched.remove("weather");
            }
        });
    }

    pub fn set_location(&self, lat: f64, lon: f64, place: String, automatic: bool, tz: String) -> FfiDashboardSnapshot {
        if regenschirm_core::location::validate(lat, lon).is_err() {
            return self.with_state(|s| {
                s.generation += 1;
                s.lat = None; s.lon = None; s.place = String::new();
                s.place_state = None; s.place_country = None;
                s.current = None; s.current_saved = None; s.weather = None; s.alerts = None; s.radar = None;
                s.storms = None; s.warning_map = None; s.air = None; s.uv = None;
                s.sun = None; s.pressure = None; s.pollen = None; s.biowetter = None;
                s.fire_danger = None; s.flood = None; s.report = None; s.report_state = None;
                s.aurora = None; s.climate = None;
                s.rain_samples = None;
                s.radar_frames_state = None; s.rain_nowcast_value = None;
                s.fetched.clear();
                s.snapshot_inner()
            });
        }
        // Bump the generation before loading the cache: a call that starts later
        // always wins over an earlier one still loading its bundle.
        let (cache, lang, generation, extend, confidence) = self.with_state(|s| {
            s.generation += 1;
            (
                s.cache.clone(),
                s.lang_code(),
                s.generation,
                s.settings.horizon_extend,
                s.settings.confidence_band,
            )
        });
        // Load disk cache outside the mutex so slow storage never blocks other clients.
        let bundle = load_bundle(&cache, lat, lon, lang, automatic, extend, confidence);
        self.with_state(|s| {
            // A newer set_location started while this bundle loaded: never apply
            // the superseded place over it.
            if s.generation != generation {
                return s.snapshot_inner();
            }
            s.lat = Some(lat); s.lon = Some(lon); s.place = place; s.automatic = automatic; s.tz = tz;
            s.place_state = None;
            s.place_country = None;
            // A manual city already carries its own name; automatic places are
            // resolved by reverse geocoding without touching weather providers.
            s.place_resolved = !automatic;
            s.used_nominatim = !automatic;
            // ipwho.is is only a source of the coordinate when this exact fix
            // came from the IP fallback, not from a later GPS update.
            s.used_ip = automatic && s.last_ip.is_some_and(|(la, lo)| {
                (la - lat).abs() < 1e-6 && (lo - lon).abs() < 1e-6
            });
            // Everything below belongs to the previous coordinates: drop it so
            // the new place never shows the old city's radar, warnings or pollen.
            s.current = None; s.current_saved = None; s.weather = None; s.alerts = None; s.radar = None;
            s.storms = None; s.warning_map = None; s.air = None; s.uv = None;
            s.sun = None; s.pressure = None; s.pollen = None; s.biowetter = None;
            s.fire_danger = None; s.flood = None; s.report = None; s.report_state = None;
            s.aurora = None; s.climate = None;
            s.rain_samples = None;
            s.radar_frames_state = None; s.rain_nowcast_value = None;
            s.fetched.clear();
            s.apply_cached(bundle);
            s.snapshot_inner()
        })
    }

    /// Resolve the main place name (and region/country) for the current
    /// automatic location via Nominatim, independent of Bright Sky.
    pub fn resolve_place(&self) -> Result<(), FfiError> {
        let (lat, lon, automatic, resolved, backoff, cache, lang, generation) = self.with_state(|s| {
            let fetched = s.fetched.get("place").and_then(|e| {
                UNIX_EPOCH.checked_add(std::time::Duration::from_secs(*e as u64))
            });
            let backoff = !ttl::is_stale(fetched, ttl::ALERTS_TTL_SECS);
            (
                s.lat, s.lon, s.automatic, s.place_resolved, backoff,
                s.cache.clone(), s.lang_code(), s.generation,
            )
        });
        let (Some(lat), Some(lon)) = (lat, lon) else { return Ok(()) };
        if !automatic || resolved || backoff {
            return Ok(());
        }
        let place = match location::reverse_geocode_cached(&cache, lat, lon, lang) {
            Ok(place) => place,
            Err(e) => {
                self.with_state(|s| {
                    if s.still_at_gen(lat, lon, generation) {
                        s.mark_retry("place", ttl::ALERTS_TTL_SECS);
                    }
                });
                return Err(err(e));
            }
        };
        self.with_state(|s| {
            if s.still_at_gen(lat, lon, generation) && s.automatic {
                s.place = place.city;
                s.place_state = place.state;
                s.place_country = place.country;
                s.place_resolved = true;
                s.used_nominatim = true;
                s.fetched.remove("place");
            }
        });
        Ok(())
    }

    /// Clear the Bright Sky outage cooldown (manual refresh).
    pub fn reset_provider_backoff(&self) {
        regenschirm_core::provider::reset_brightsky_backoff();
    }

    /// Returns true when the national provider recovered from the Open-Meteo
    /// fallback, so dependent feeds should be refreshed immediately.
    pub fn fetch_current(&self) -> Result<bool, FfiError> {
        let (lat, lon, tz, generation) = self.loc_gen()?;
        let cache = self.with_state(|s| s.cache.clone());
        let resp = match api::current_weather(lat, lon, &tz) {
            Ok(resp) => resp,
            Err(e) => {
                self.mark_failed(lat, lon, generation, "current", ttl::CURRENT_TTL_SECS);
                return Err(err(e));
            }
        };
        let recovered = self.with_state(|s| {
            if !s.still_at_gen(lat, lon, generation) { return false; }
            let recovered = s.current.as_ref().is_some_and(|prev| prev.fallback) && !resp.fallback;
            if recovered {
                // The national service is back: invalidate feeds that failed or
                // ran on fallback so they refetch from it right away.
                s.fetched.remove("alerts");
                s.fetched.remove("radar");
                if s.weather.as_ref().is_some_and(|w| w.fallback) {
                    s.fetched.remove("weather");
                }
            }
            s.current = Some(resp.clone());
            s.current_saved = Some(now_epoch());
            s.mark("current");
            recovered
        });
        if self.with_state(|s| s.still_at_gen(lat, lon, generation)) {
            cache.save("current", lat, lon, &resp);
        }
        Ok(recovered)
    }

    pub fn fetch_weather(&self) -> Result<(), FfiError> {
        let (lat, lon, tz, generation) = self.loc_gen()?;
        let (extend, confidence, settings_generation) = self.with_state(|s| {
            (s.settings.horizon_extend, s.settings.confidence_band, s.settings_generation)
        });
        let start = ttl::day_start(chrono::Local::now());
        let cache = self.with_state(|s| s.cache.clone());
        let result = api::weather(
            &cache,
            lat,
            lon,
            &start.to_rfc3339(),
            &(start + chrono::Duration::days(10)).to_rfc3339(),
            &tz,
            extend,
            confidence,
        );
        let weather_key = regenschirm_core::cache::weather_key(extend, confidence);
        self.finish_cached(
            lat, lon, generation,
            |s| s.settings_generation == settings_generation,
            "weather", ttl::WEATHER_TTL_SECS, result,
            |s, resp| s.weather = Some(resp.clone()),
            |resp| cache.save(&weather_key, lat, lon, resp),
        )
    }

    /// Returns true when the DWD report region changed and `fetch_report` should rerun.
    pub fn fetch_alerts(&self) -> Result<bool, FfiError> {
        let (lat, lon, tz, generation) = self.loc_gen()?;
        if !regenschirm_core::provider::capabilities_for(lat, lon).warnings { return Ok(false); }
        let cache = self.with_state(|s| s.cache.clone());
        let resp = match regenschirm_core::provider::alerts_cached(&cache, lat, lon, &tz) {
            Ok(resp) => resp,
            Err(e) => {
                self.mark_failed(lat, lon, generation, "alerts", ttl::ALERTS_TTL_SECS);
                return Err(err(e));
            }
        };
        let keep = self.with_state(|s| {
            if !s.still_at_gen(lat, lon, generation) { return false; }
            let new_state = resp.location.as_ref().and_then(|l| l.state.clone());
            // Only an offline last resort when no resolved main place name exists;
            // never overwrite a reverse-geocoded city with a DWD warning cell.
            if s.automatic && !s.place_resolved && s.place.is_empty() {
                if let Some(p) = ttl::place_from_alerts(true, &resp) {
                    s.place = location::clean_area_name(&p);
                }
            }
            let prev_region = report::region_for(s.report_state.as_deref(), lat, lon);
            let next_region = report::region_for(new_state.as_deref(), lat, lon);
            let loaded_region = s.report.as_ref().and_then(|o| o.as_ref()).map(|r| r.region.as_str());
            let refetch = next_region.is_some()
                && (next_region != prev_region || loaded_region.is_some_and(|r| Some(r) != next_region));
            if new_state.is_some() { s.report_state = new_state; }
            s.alerts = Some(resp);
            s.mark("alerts");
            refetch
        });
        Ok(keep)
    }

    /// Fetch one raster layer as a PNG plus its geographic bounds. The
    /// frontends decode it exactly like a radar overlay image.
    pub fn fetch_map_layer(&self, id: String) -> Result<FfiMapLayerImage, FfiError> {
        let (lat, lon, _) = self.loc()?;
        let radius = self.with_state(|s| {
            regenschirm_core::settings::radar_radius_m(&s.settings.radar_coverage) as f64
        });
        let attribution = regenschirm_core::map_layers::layers(lat, lon)
            .iter()
            .find(|layer| layer.id == id)
            .map(|layer| layer.attribution.to_string())
            .unwrap_or_default();
        let image = regenschirm_core::map_layers::fetch(&id, lat, lon, radius).map_err(err)?;
        Ok(FfiMapLayerImage {
            png: image.png, north: image.north, south: image.south,
            west: image.west, east: image.east, attribution,
        })
    }

    pub fn fetch_radar(&self) -> Result<(), FfiError> {
        let (lat, lon, tz, generation) = self.loc_gen()?;
        let caps = regenschirm_core::provider::capabilities_for(lat, lon);
        if !caps.radar && !caps.rain_nowcast { return Ok(()); }
        let coverage = self.with_state(|s| s.settings.radar_coverage.clone());
        if regenschirm_core::provider::resolve(lat, lon) != regenschirm_core::provider::ProviderId::Dwd {
            let frames = if caps.radar {
                match regenschirm_core::provider::radar_frames(lat, lon, &coverage) {
                    Ok(frames) => frames,
                    Err(e) => {
                        self.mark_failed(lat, lon, generation, "radar", ttl::RADAR_TTL_SECS);
                        return Err(err(e));
                    }
                }
            } else {
                RadarFrames::default()
            };
            let rain = if caps.rain_nowcast {
                regenschirm_core::provider::rain_nowcast(lat, lon, &tz, Utc::now(), &coverage)
                    .ok()
                    .flatten()
            } else {
                None
            };
            self.with_state(|s| {
                // A slow answer for the old coverage must not overwrite a newer request.
                if s.still_at_gen(lat, lon, generation) && s.settings.radar_coverage == coverage {
                    s.radar = None;
                    s.radar_frames_state = (!frames.is_empty()).then_some(frames);
                    s.rain_nowcast_value = rain;
                    s.mark("radar");
                }
            });
            return Ok(());
        }
        let (_bucket, req_lat, req_lon, distance) = radar_request_for(&coverage, lat, lon);
        let now = chrono::Local::now();
        let date = floor5(now - chrono::Duration::hours(2)).to_rfc3339();
        let last = floor5(now + chrono::Duration::hours(2)).to_rfc3339();
        let resp = match api::radar(req_lat, req_lon, distance, &date, &last, &tz) {
            Ok(resp) => resp,
            Err(e) => {
                self.mark_failed(lat, lon, generation, "radar", ttl::RADAR_TTL_SECS);
                return Err(err(e));
            }
        };
        // Extract only the point samples (a few dozen values) outside the lock;
        // snapshot() then re-evaluates them against the current time. Frames
        // stay compressed here and are decoded one at a time in
        // `render_radar_frame` (the 500 km crop is ~100 MB decoded).
        let samples = radar::samples_from_response(&resp, lat, lon, Utc::now());
        self.with_state(|s| {
            // A slow 500 km answer must not overwrite a newer, smaller
            // coverage request the user switched to while it was downloading.
            if s.still_at_gen(lat, lon, generation) && s.settings.radar_coverage == coverage {
                s.radar = Some(resp);
                s.rain_samples = samples;
                s.radar_frames_state = None;
                s.mark("radar");
            }
        });
        Ok(())
    }

    pub fn fetch_storms(&self) -> Result<(), FfiError> {
        let (lat, lon, _, generation) = self.loc_gen()?;
        if !regenschirm_core::provider::capabilities_for(lat, lon).storms { return Ok(()); }
        let result = regenschirm_core::provider::storms(lat, lon, Utc::now());
        let value = match result {
            Ok(v) => v,
            Err(e) => {
                self.mark_failed(lat, lon, generation, "storms", ttl::STORMS_TTL_SECS);
                return Err(err(e));
            }
        };
        self.with_state(|s| if s.still_at_gen(lat, lon, generation) { s.storms = Some(value); s.mark("storms"); });
        Ok(())
    }

    /// Lightweight storm fetch for the watch, which only needs the nowcast.
    pub fn fetch_storms_local(&self) -> Result<(), FfiError> {
        let (lat, lon, _, generation) = self.loc_gen()?;
        if !regenschirm_core::provider::capabilities_for(lat, lon).storms { return Ok(()); }
        let value = match regenschirm_core::provider::storms_local(lat, lon, Utc::now()) {
            Ok(v) => v,
            Err(e) => {
                self.mark_failed(lat, lon, generation, "storms", ttl::STORMS_TTL_SECS);
                return Err(err(e));
            }
        };
        self.with_state(|s| if s.still_at_gen(lat, lon, generation) { s.storms = Some(value); s.mark("storms"); });
        Ok(())
    }

    pub fn fetch_warning_map(&self) -> Result<(), FfiError> {
        let (lat, lon, _, generation) = self.loc_gen()?;
        let caps = regenschirm_core::provider::capabilities_for(lat, lon);
        // Warning polygons live on the map even where there is no radar.
        if !caps.warning_map { return Ok(()); }
        let value = match regenschirm_core::provider::warning_map(lat, lon, Utc::now()) {
            Ok(v) => v,
            Err(e) => {
                self.mark_failed(lat, lon, generation, "warning_map", ttl::WARNING_MAP_TTL_SECS);
                return Err(err(e));
            }
        };
        self.with_state(|s| if s.still_at_gen(lat, lon, generation) { s.warning_map = Some(value); s.mark("warning_map"); });
        Ok(())
    }

    /// True when two fixes fall in different warning regions.
    pub fn warning_region_changed(
        &self, from_lat: f64, from_lon: f64, to_lat: f64, to_lon: f64,
    ) -> bool {
        regenschirm_core::provider::warning_region_changed(from_lat, from_lon, to_lat, to_lon)
    }

    pub fn fetch_air(&self) -> Result<(), FfiError> {
        let (lat, lon, _, generation) = self.loc_gen()?;
        let result = regenschirm_core::air::fetch(lat, lon);
        let cache = self.with_state(|s| s.cache.clone());
        self.finish_cached(
            lat, lon, generation, |_| true, "air", ttl::AIR_TTL_SECS, result,
            |s, resp| s.air = Some(resp.clone()),
            |resp| cache.save("air", lat, lon, resp),
        )
    }

    pub fn fetch_uv(&self) -> Result<(), FfiError> {
        let (lat, lon, _, generation) = self.loc_gen()?;
        let result = regenschirm_core::provider::official_uv(lat, lon);
        let cache = self.with_state(|s| s.cache.clone());
        self.finish_cached(
            lat, lon, generation, |_| true, "uv", ttl::UV_TTL_SECS, result,
            |s, resp| s.uv = Some(resp.clone()),
            |resp| cache.save("uv", lat, lon, resp),
        )
    }

    pub fn fetch_sun(&self) -> Result<(), FfiError> {
        let (lat, lon, _, generation) = self.loc_gen()?;
        let result = sun::fetch(lat, lon);
        let cache = self.with_state(|s| s.cache.clone());
        self.finish_cached(
            lat, lon, generation, |_| true, "sun", ttl::SUN_TTL_SECS, result,
            |s, resp| s.sun = Some(resp.clone()),
            |resp| cache.save("sun", lat, lon, resp),
        )
    }

    pub fn fetch_pressure(&self) -> Result<(), FfiError> {
        let (lat, lon, _, generation) = self.loc_gen()?;
        let result = pressure::fetch(lat, lon);
        let cache = self.with_state(|s| s.cache.clone());
        self.finish_cached(
            lat, lon, generation, |_| true, "pressure", ttl::PRESSURE_TTL_SECS, result,
            |s, resp| s.pressure = Some(resp.clone()),
            |resp| cache.save("pressure", lat, lon, resp),
        )
    }

    pub fn fetch_pollen(&self) -> Result<(), FfiError> {
        let (lat, lon, _, generation) = self.loc_gen()?;
        let result = regenschirm_core::provider::pollen(lat, lon);
        let cache = self.with_state(|s| s.cache.clone());
        self.finish_cached(
            lat, lon, generation, |_| true, "pollen", ttl::POLLEN_TTL_SECS, result,
            |s, resp| s.pollen = Some(resp.clone()),
            |resp| cache.save("pollen", lat, lon, resp),
        )
    }

    pub fn fetch_biowetter(&self) -> Result<(), FfiError> {
        let (lat, lon, _, generation) = self.loc_gen()?;
        let value = match regenschirm_core::provider::biowetter(lat, lon) {
            Ok(v) => v,
            Err(e) => {
                self.mark_failed(lat, lon, generation, "biowetter", ttl::BIOWETTER_TTL_SECS);
                return Err(err(e));
            }
        };
        self.with_state(|s| if s.still_at_gen(lat, lon, generation) { s.biowetter = Some(value); s.mark("biowetter"); });
        Ok(())
    }

    pub fn fetch_fire_danger(&self) -> Result<(), FfiError> {
        let (lat, lon, _, generation) = self.loc_gen()?;
        let cache = self.with_state(|s| s.cache.clone());
        let value = match regenschirm_core::provider::fire_danger(&cache, lat, lon) {
            Ok(v) => v,
            Err(e) => {
                self.mark_failed(lat, lon, generation, "fire_danger", ttl::FIRE_DANGER_TTL_SECS);
                return Err(err(e));
            }
        };
        self.with_state(|s| if s.still_at_gen(lat, lon, generation) { s.fire_danger = Some(value); s.mark("fire_danger"); });
        Ok(())
    }

    pub fn fetch_flood(&self) -> Result<(), FfiError> {
        let (lat, lon, _, generation) = self.loc_gen()?;
        let value = match regenschirm_core::provider::flood(lat, lon) {
            Ok(v) => v,
            Err(e) => {
                self.mark_failed(lat, lon, generation, "flood", ttl::FLOOD_TTL_SECS);
                return Err(err(e));
            }
        };
        self.with_state(|s| if s.still_at_gen(lat, lon, generation) { s.flood = Some(value); s.mark("flood"); });
        Ok(())
    }

    pub fn fetch_aurora(&self) -> Result<(), FfiError> {
        let (lat, lon, _, generation) = self.loc_gen()?;
        let cloud_cover = self.with_state(|s| {
            s.current.as_ref().and_then(|c| c.weather.cloud_cover)
        });
        let report = match regenschirm_core::aurora::fetch(lat, lon, cloud_cover, Utc::now()) {
            Ok(v) => v,
            Err(e) => {
                self.mark_failed(lat, lon, generation, "aurora", ttl::AURORA_TTL_SECS);
                return Err(err(e));
            }
        };
        let cache = self.with_state(|s| s.cache.clone());
        let keep = self.with_state(|s| {
            if s.still_at_gen(lat, lon, generation) {
                s.aurora = Some(report.clone());
                s.mark("aurora");
                true
            } else {
                false
            }
        });
        if keep {
            cache.save("aurora", lat, lon, &report);
        }
        Ok(())
    }

    pub fn fetch_climate(&self) -> Result<(), FfiError> {
        let (lat, lon, _, generation) = self.loc_gen()?;
        let cache = self.with_state(|s| s.cache.clone());
        let normals = match regenschirm_core::climate::load_or_fetch(&cache, lat, lon) {
            Ok(v) => v,
            Err(e) => {
                self.mark_failed(lat, lon, generation, "climate", ttl::CLIMATE_TTL_SECS);
                return Err(err(e));
            }
        };
        self.with_state(|s| if s.still_at_gen(lat, lon, generation) {
            s.climate = Some(normals);
            s.mark("climate");
        });
        Ok(())
    }

    pub fn fetch_report(&self) -> Result<(), FfiError> {
        let (lat, lon, _, generation) = self.loc_gen()?;
        let state_name = self.with_state(|s| s.report_state.clone());
        let value = match regenschirm_core::provider::report(lat, lon, state_name.as_deref()) {
            Ok(v) => v,
            Err(e) => {
                self.mark_failed(lat, lon, generation, "report", ttl::REPORT_TTL_SECS);
                return Err(err(e));
            }
        };
        self.with_state(|s| if s.still_at_gen(lat, lon, generation) { s.report = Some(value); s.mark("report"); });
        Ok(())
    }

    pub fn stale_sources(&self) -> FfiStaleFlags {
        self.with_state(|s| {
            let stale = |key: &'static str, ttl_secs: u64| {
                let fetched = s.fetched.get(key).and_then(|e| {
                    UNIX_EPOCH.checked_add(std::time::Duration::from_secs(*e as u64))
                });
                ttl::is_stale(fetched, ttl_secs)
            };
            let current_ttl = if s.current.as_ref().is_some_and(|c| c.fallback) {
                ttl::FALLBACK_TTL_SECS
            } else {
                ttl::CURRENT_TTL_SECS
            };
            let weather_ttl = if s.weather.as_ref().is_some_and(|w| w.fallback) {
                ttl::FALLBACK_TTL_SECS
            } else {
                ttl::WEATHER_TTL_SECS
            };
            let sun_fetched = s.fetched.get("sun").and_then(|e| {
                UNIX_EPOCH.checked_add(std::time::Duration::from_secs(*e as u64))
            });
            FfiStaleFlags {
                current: stale("current", current_ttl),
                weather: stale("weather", weather_ttl),
                alerts: stale("alerts", ttl::ALERTS_TTL_SECS),
                radar: stale("radar", ttl::RADAR_TTL_SECS),
                storms: stale("storms", ttl::STORMS_TTL_SECS),
                warning_map: stale("warning_map", ttl::WARNING_MAP_TTL_SECS),
                air: stale("air", ttl::AIR_TTL_SECS),
                uv: stale("uv", ttl::UV_TTL_SECS),
                sun: ttl::is_stale(sun_fetched, ttl::SUN_TTL_SECS) || ttl::sun_stale(sun_fetched, chrono::Local::now()),
                pressure: stale("pressure", ttl::PRESSURE_TTL_SECS),
                pollen: stale("pollen", ttl::POLLEN_TTL_SECS),
                biowetter: stale("biowetter", ttl::BIOWETTER_TTL_SECS),
                fire_danger: stale("fire_danger", ttl::FIRE_DANGER_TTL_SECS),
                flood: stale("flood", ttl::FLOOD_TTL_SECS),
                report: stale("report", ttl::REPORT_TTL_SECS),
                aurora: stale("aurora", ttl::AURORA_TTL_SECS),
                climate: stale("climate", ttl::CLIMATE_TTL_SECS),
            }
        })
    }

    pub fn snapshot(&self) -> FfiDashboardSnapshot {
        self.with_state(|s| s.snapshot_inner())
    }

    pub fn metric_detail(&self, kind: FfiMetricKind) -> Option<FfiMetricDetailModel> {
        let kind: MetricKind = kind.into();
        self.with_state(|s| {
            let (value, _, _) = s.tile_value(kind);
            let value = if kind == MetricKind::Moon {
                let phase_name = s.sun.as_ref()
                    .and_then(|sun| sun.moon_phase.as_deref())
                    .map(|p| tr(sun::moon_phase_key(p)))
                    .unwrap_or_else(|| value.clone().unwrap_or_default());
                match s.tile_sub(MetricKind::Moon) {
                    Some(sub) => format!("{phase_name} · {sub}"),
                    None => phase_name,
                }
            } else {
                value.unwrap_or_default()
            };
            let uv_peak = s.air.as_ref().and_then(|a| a.today_uv_peak()).map(|(_, t)| t);
            let input = viewmodel::MetricInputs {
                value,
                aurora: s.aurora.as_ref(),
                gusts: s.current.as_ref().and_then(|c| c.weather.wind_gust_speed_10),
                dew_point: s.current.as_ref().and_then(|c| c.weather.dew_point),
                sun: s.sun.as_ref(),
                air: s.air.as_ref().map(|a| &a.current),
                pressure: s.pressure.as_ref(),
                pollen: s.pollen.as_ref().and_then(|o| o.as_ref()),
                // Bright Sky reports solar_60 in kWh/m²; the detail shows W/m².
                solar_wm2: s.current.as_ref().and_then(|c| c.weather.solar_60)
                    .filter(|v| v.is_finite() && *v >= 0.0)
                    .map(|kwh| kwh * 1000.0),
                dwd_uv: s.uv.as_ref().and_then(|o| o.as_ref()),
                uv_peak_time: uv_peak.as_deref(),
                biowetter: s.biowetter.as_ref().and_then(|o| o.as_ref()),
                fire_danger: s.fire_danger.as_ref().and_then(|o| o.as_ref()),
                flood: s.flood.as_ref().and_then(|o| o.as_ref()),
                provider: s.lat.zip(s.lon).map(|(la, lo)| regenschirm_core::provider::resolve(la, lo)),
            };
            let now = chrono::Local::now();
            let m = viewmodel::metric_detail_model(kind, &input, &s.units, &s.settings, now.date_naive(), now.hour());
            let lv = |rows: &Vec<(String, String)>| rows.iter().map(|(l, v)| FfiLabelValue { label: l.clone(), value: v.clone() }).collect();
            Some(FfiMetricDetailModel {
                kind: m.kind.into(), title: m.title, value: m.value,
                current_rows: lv(&m.current_rows), pollutants: lv(&m.pollutants),
                dwd_uv_days: lv(&m.dwd_uv_days), pollen_rows: lv(&m.pollen_rows),
                pollen_kinds: m.pollen_kinds,
                biowetter_today: m.biowetter_today, biowetter_recomms: m.biowetter_recomms,
                biowetter_outlook: m.biowetter_outlook, fire_danger_days: lv(&m.fire_danger_days),
                description: m.description,
                scale_bands: m.scale_bands.into_iter().map(|b| FfiScaleBand {
                    range: b.range, meaning: b.meaning,
                    tone_hex: b.tone.map(|t| t.hex_color().to_string()),
                }).collect(),
                good_to_know: m.good_to_know, source: m.source,
            })
        })
    }

    /// Fritsch-Carlson tangents for the next-48h temperature curve (core viewmodel).
    pub fn hourly_tangents(&self) -> Vec<f64> {
        self.with_state(|s| {
            let now = chrono::Local::now().fixed_offset();
            let records = next48_records(s, now);
            let xs: Vec<f64> = records.iter().enumerate().map(|(i, _)| i as f64).collect();
            let ys: Vec<f64> = records.iter().map(|r| r.temperature.unwrap_or(0.0)).collect();
            viewmodel::monotone_tangents(&xs, &ys)
        })
    }

    pub fn hourly_overview(&self, wind_mode: bool) -> String {
        self.with_state(|s| {
            let now = chrono::Local::now().fixed_offset();
            let records = next48_records(s, now);
            viewmodel::hourly_overview(&records, wind_mode, &s.units)
        })
    }

    pub fn radar_frames(&self) -> Vec<String> {
        self.with_state(|s| {
            if let Some(frames) = &s.radar_frames_state {
                return frames.timestamps();
            }
            s.radar.as_ref().map(|r| r.radar.iter().map(|f| f.timestamp.clone()).collect()).unwrap_or_default()
        })
    }

    pub fn render_radar_frame(&self, index: u32, max_dim: u32) -> Option<FfiRadarOverlayImage> {
        let max_dim = max_dim.min(1024);
        // Clone only the requested frame, never the whole animation; a
        // 500 km DWD set is ~100 MB decoded.
        let frame = self.with_state(|s| {
            s.radar_frames_state
                .as_ref()?
                .frames
                .get(index as usize)
                .map(|(_, frame)| frame.clone())
        });
        if let Some(frame) = frame {
            return match frame {
                RadarFrameData::Overlay(img) => {
                    let (w, h, rgba) = radar::downscale_rgba(&img.rgba, img.width, img.height, max_dim);
                    Some(FfiRadarOverlayImage {
                        width: w, height: h, north: img.north, south: img.south,
                        west: img.west, east: img.east, rgba,
                    })
                }
                RadarFrameData::Grid(grid) => {
                    let img = radar::render_mercator_rgba(&grid, max_dim)?;
                    Some(FfiRadarOverlayImage {
                        width: img.width, height: img.height, north: img.north, south: img.south,
                        west: img.west, east: img.east, rgba: img.rgba,
                    })
                }
                RadarFrameData::Png { bytes, north, south, west, east } => {
                    let img = radar::overlay_from_png(&bytes, north, south, west, east, true)?;
                    let (w, h, rgba) = radar::downscale_rgba(&img.rgba, img.width, img.height, max_dim);
                    Some(FfiRadarOverlayImage {
                        width: w, height: h, north, south, west, east, rgba,
                    })
                }
            };
        }
        // DWD: decode only the requested frame from the cached response.
        let (frame, bbox) = self.with_state(|s| {
            let resp = s.radar.as_ref()?;
            let frame = resp.radar.get(index as usize)?.clone();
            Some((frame, resp.bbox.clone()?))
        })?;
        let grid = radar::decode(&frame.precipitation_5, &bbox).ok()?;
        let img = radar::render_mercator_rgba(&grid, max_dim)?;
        Some(FfiRadarOverlayImage {
            width: img.width, height: img.height, north: img.north, south: img.south,
            west: img.west, east: img.east, rgba: img.rgba,
        })
    }

    pub fn warning_map_geojson(&self) -> String {
        self.with_state(|s| match &s.warning_map {
            Some(map) => warning_map::to_geojson_at(map, Utc::now()),
            None => r#"{"type":"FeatureCollection","features":[]}"#.to_string(),
        })
    }

    pub fn hit_test_warning(&self, lat: f64, lon: f64) -> Option<FfiWarningPopup> {
        self.with_state(|s| {
            let now = Utc::now();
            let area = s.warning_map.as_ref().and_then(|m| m.hit_test_at(lat, lon, now))?;
            let (r, g, b) = area.color;
            let validity = regenschirm_core::alerts::validity_text_at(
                area.onset.as_deref(),
                area.expires.as_deref(),
                &s.units,
                now,
            );
            Some(FfiWarningPopup {
                event: area.event.clone(), severity: area.severity.clone(),
                color_hex: format!("#{:02x}{:02x}{:02x}", (r * 255.0).round() as u8, (g * 255.0).round() as u8, (b * 255.0).round() as u8),
                headline: area.headline.clone(), description: area.description.clone(),
                instruction: area.instruction.clone(), expires: area.expires.clone(),
                validity,
            })
        })
    }

    /// `frame_index` indexes the radar frame timestamps; the matching 5-minute
    /// storm bucket is derived from that frame's timestamp. Without any radar
    /// timeline (DMI/FMI lightning map) all recent strikes are returned.
    pub fn storms_geojson(&self, frame_index: u32) -> FfiStormGeoJson {
        let radar_available = self
            .loc()
            .map(|(lat, lon, _)| regenschirm_core::provider::capabilities_for(lat, lon).radar)
            .unwrap_or(false);
        self.with_state(|s| {
            let bucket = s.radar.as_ref()
                .and_then(|r| r.radar.get(frame_index as usize))
                .and_then(|f| storms::bucket_ts(&f.timestamp))
                .or_else(|| {
                    s.radar_frames_state.as_ref()
                        .and_then(|frames| frames.timestamps().get(frame_index as usize).cloned())
                        .and_then(|ts| storms::bucket_ts(&ts))
                });
            let now_bucket = storms::bucket_epoch(Utc::now().timestamp()) + frame_index as i64;
            let bucket = storms::display_bucket(radar_available, bucket, now_bucket);
            match &s.storms {
                Some(data) => {
                    let (polygons, points) = storms::to_geojson(data, bucket);
                    FfiStormGeoJson { polygons, points, has_areas: data.has_areas() }
                }
                None => FfiStormGeoJson {
                    polygons: r#"{"type":"FeatureCollection","features":[]}"#.into(),
                    points: r#"{"type":"FeatureCollection","features":[]}"#.into(),
                    has_areas: false,
                },
            }
        })
    }

    pub fn search_city(&self, query: String) -> Result<Vec<FfiPlace>, FfiError> {
        let query: String = query.chars().take(200).collect();
        let lang = regenschirm_core::i18n::lang().code();
        location::search_city(&query, lang).map(|places| {
            places.into_iter().map(|p: Place| FfiPlace { name: p.name, lat: p.lat, lon: p.lon }).collect()
        }).map_err(err)
    }

    pub fn ip_location(&self) -> Result<FfiLocation, FfiError> {
        let (lat, lon, city) = location::ip_location().map_err(err)?;
        self.with_state(|s| s.last_ip = Some((lat, lon)));
        Ok(FfiLocation { lat, lon, city, ip: true })
    }

    pub fn saved_places_preview(&self, fetch_stale: bool) -> Vec<FfiSavedPlacePreview> {
        let (saved_json, cache, units, tz) = self.with_state(|s| {
            (
                s.settings.saved_locations.clone(),
                s.cache.clone(),
                s.units,
                if s.tz.is_empty() { "Etc/UTC".to_string() } else { s.tz.clone() },
            )
        });
        let saved: Vec<SavedLocation> = location::parse_saved(&saved_json);
        std::thread::scope(|scope| {
            let handles: Vec<_> = saved.into_iter().map(|place| {
                let cache = &cache;
                let tz = &tz;
                scope.spawn(move || {
                    let mut cur = cache.load::<CurrentResponse>("current", place.lat, place.lon, ttl::CURRENT_TTL_SECS as i64).map(|(v, _)| v);
                    let mut al = regenschirm_core::provider::cached_alerts(
                        cache, place.lat, place.lon, ttl::ALERTS_TTL_SECS as i64,
                    ).map(|(v, _)| v);
                    if fetch_stale && (cur.is_none() || al.is_none()) {
                        if cur.is_none() {
                            cur = api::current_weather(place.lat, place.lon, tz).ok();
                            if let Some(c) = &cur { cache.save("current", place.lat, place.lon, c); }
                        }
                        if al.is_none() {
                            al = regenschirm_core::provider::alerts_cached(cache, place.lat, place.lon, tz).ok();
                        }
                    }
                    FfiSavedPlacePreview {
                        name: place.name, lat: place.lat, lon: place.lon,
                        icon: cur.as_ref().and_then(|c| c.weather.icon.clone()),
                        temp_c: cur.as_ref().and_then(|c| c.weather.temperature),
                        temp_text: cur.as_ref().and_then(|c| c.weather.temperature).map(|t| units.temperature(t)),
                        has_warning: al.as_ref().is_some_and(|a| {
                            visible_alerts(a, Utc::now()).iter().any(|alert| !alert.is_cancel)
                        }),
                    }
                })
            }).collect();
            handles.into_iter().map(|handle| {
                handle.join().unwrap_or_else(|_| FfiSavedPlacePreview {
                    name: String::new(), lat: 0.0, lon: 0.0, icon: None, temp_c: None,
                    temp_text: None, has_warning: false,
                })
            }).collect()
        })
    }

    /// Side-by-side 5-day comparison of the saved places from the preview cache.
    pub fn compare_places(&self, fetch_stale: bool) -> Vec<FfiPlaceComparison> {
        let (saved_json, cache, tz, units, extend, confidence) = self.with_state(|s| {
            (
                s.settings.saved_locations.clone(),
                s.cache.clone(),
                if s.tz.is_empty() { "Etc/UTC".to_string() } else { s.tz.clone() },
                s.units,
                s.settings.horizon_extend,
                s.settings.confidence_band,
            )
        });
        let places = location::parse_saved(&saved_json);
        regenschirm_core::compare::compare_places(
            &cache, &places, &tz, fetch_stale, extend, confidence, Utc::now(),
        )
            .into_iter()
            .map(|p| FfiPlaceComparison {
                name: p.name, lat: p.lat, lon: p.lon,
                temp_text: p.temperature.map(|t| units.temperature(t)),
                icon: p.icon,
                condition: p.condition.as_deref().map(|c| viewmodel::condition_text(Some(c))),
                alert_count: p.alert_count,
                max_alert_severity: p.max_alert_severity,
                has_civil_alert: p.has_civil_alert,
                days: p.days.into_iter().map(|d| FfiCompareDay {
                    date: d.date.to_string(),
                    weekday: viewmodel::weekday_short(d.date.weekday()),
                    icon: d.icon,
                    tmin_text: d.tmin.map(|t| units.temperature(t)),
                    tmax_text: d.tmax.map(|t| units.temperature(t)),
                    precip_text: d.precip_known.then(|| units.precip(d.precip_sum)),
                }).collect(),
            })
            .collect()
    }

    /// `year <= 0` means the last five occurrences; otherwise that single year.
    pub fn fetch_history(&self, month: u32, day: u32, year: i32) -> Result<FfiHistoryModel, FfiError> {
        let (lat, lon, tz) = self.loc()?;
        let cache = self.with_state(|s| s.cache.clone());
        let units = self.with_state(|s| s.units);
        let choice = if year <= 0 { YearChoice::LastFive } else { YearChoice::Year(year) };
        let today = chrono::Local::now().date_naive();
        let dates = history::target_dates(month, day, choice, today);
        let entries = history::fetch_dates(&cache, lat, lon, &tz, &dates).map_err(err)?;
        let model = viewmodel::HistoryModel::from_entries(&entries);
        let summary = history::Summary::from_entries(&entries);
        Ok(FfiHistoryModel {
            rows: model.rows.iter().map(|d| FfiDailyRow {
                date: d.date.to_string(), weekday: d.weekday.clone(), tmin: d.tmin, tmax: d.tmax,
                precip_sum: d.precip_sum, prob_max: d.prob_max,
                tmin_text: d.tmin.map(|v| units.temperature(v)),
                tmax_text: d.tmax.map(|v| units.temperature(v)),
                precip_text: if d.precip_known { units.precip(d.precip_sum) } else { "–".into() },
                wind_text: d.wind_max.map(|v| units.wind(v)),
                gust_text: d.gust_max.map(|v| units.wind(v)),
                sunshine_text: d.sunshine_min.map(|m| format!("{} h", units.number(m / 60.0, 1))),
                icon: d.icon.clone(),
                wind_max: d.wind_max, gust_max: d.gust_max, sunshine_min: d.sunshine_min,
                precip_q10: None, precip_q90: None, precip_range_text: None,
                periods: d.periods.iter().map(|(t, p, known, k, i)| FfiDayPeriod {
                    temp_max: *t, precip_sum: *p,
                    temp_text: t.map(|v| units.temperature(v)),
                    precip_text: if *known { units.precip(*p) } else { "–".into() },
                    kind: k.clone(), icon: i.clone(),
                }).collect(),
            }).collect(),
            days_with_data: summary.as_ref().map(|s| s.days_with_data as u32).unwrap_or(0),
            avg_tmin: model.avg_tmin, avg_tmax: model.avg_tmax,
            avg_tmin_text: model.avg_tmin.map(|v| units.temperature(v)),
            avg_tmax_text: model.avg_tmax.map(|v| units.temperature(v)),
            min_temp: model.min_temp, max_temp: model.max_temp,
            rainy_days: model.rainy_days as u32, avg_precip_mm: model.avg_precip_mm.unwrap_or(0.0),
            avg_precip_text: model.avg_precip_mm.map(|v| units.precip(v)).unwrap_or_else(|| "–".into()),
            avg_sunshine_h: model.avg_sunshine_h,
            avg_sunshine_text: model.avg_sunshine_h.map(|h| format!("{} h", units.number(h, 1))),
        })
    }

    pub fn check_notifications(&self, lat: f64, lon: f64, tz: String, settings: FfiAppSettings, system_language: String, clock_12h: bool) -> FfiNotificationCheckResult {
        let settings: AppSettings = settings.into();
        apply_lang(&settings, &system_language);
        let units = effective_units(&settings, &system_language, clock_12h);
        let now = chrono::Local::now();
        let today = now.date_naive().to_string();
        let caps = regenschirm_core::provider::capabilities_for(lat, lon);
        let mut should_retry = false;
        let cache = self.with_state(|s| s.cache.clone());
        let alerts = if settings.notify_warnings && caps.warnings {
            match regenschirm_core::provider::alerts_cached(&cache, lat, lon, &tz) {
                Ok(resp) => {
                    if resp.civil_failed { should_retry = true; }
                    Some(resp)
                }
                Err(_) => {
                    should_retry = true;
                    None
                }
            }
        } else { None };
        let rain_due = settings.notify_rain
            && caps.rain_nowcast
            && notifications::rain_notify_allowed(
                now.hour(), settings.last_rain_notify, now.timestamp(),
            );
        let rain = if rain_due {
            match regenschirm_core::provider::rain_nowcast(
                lat, lon, &tz, Utc::now(), &settings.radar_coverage,
            ) {
                Ok(value) => value,
                Err(_) => {
                    should_retry = true;
                    None
                }
            }
        } else { None };
        let storm = if settings.notify_storms
            && caps.storms
            && notifications::storm_notify_allowed(settings.last_storm_notify, now.timestamp())
        {
            let offset = *now.offset();
            match regenschirm_core::provider::storms_local(lat, lon, Utc::now()) {
                Ok(data) => data.nowcast(lat, lon, Utc::now(), offset),
                Err(_) => {
                    should_retry = true;
                    None
                }
            }
        } else { None };
        // The pollen index updates once a day; do not fetch it before the
        // notification window or after today's alert was already sent.
        let pollen_due = settings.notify_pollen
            && notifications::pollen_notify_allowed(&today, now.hour(), &settings.last_pollen_notify_date);
        let pollen_rep = if pollen_due && caps.pollen {
            match regenschirm_core::provider::pollen(lat, lon) {
                Ok(value) => value,
                Err(_) => {
                    should_retry = true;
                    None
                }
            }
        } else { None };
        let aurora_report = if settings.notify_aurora
            && lat.abs() >= regenschirm_core::aurora::MIN_LAT
            && notifications::aurora_notify_allowed(
                settings.last_aurora_notify, now.timestamp(),
            )
        {
            let cloud = regenschirm_core::provider::current_weather(lat, lon, &tz)
                .ok()
                .and_then(|c| c.weather.cloud_cover);
            match regenschirm_core::aurora::fetch(lat, lon, cloud, Utc::now()) {
                Ok(report) => Some(report),
                Err(_) => {
                    should_retry = true;
                    None
                }
            }
        } else { None };
        let place = notifications::place_id(lat, lon);
        let now_utc = Utc::now();
        let r = notifications::check_notifications(
            alerts.as_ref(), rain, storm, pollen_rep.as_ref(), aurora_report.as_ref(),
            &settings, &units, now_utc, &today, now.hour(), &place,
        );
        let regenschirm_core::notifications::NotificationCheckResult {
            mut events, mut notified_alerts, last_rain_notify, last_storm_notify,
            last_pollen_notify_date, last_aurora_notify,
        } = r;
        if settings.notify_warnings && settings.notify_saved_places {
            let saved = location::parse_saved(&settings.saved_locations);
            let saved = notifications::saved_places_to_watch(&saved, lat, lon);
            let fetched = regenschirm_core::provider::map_ordered(&saved, 4, |place| {
                if !regenschirm_core::provider::capabilities_for(place.lat, place.lon).warnings {
                    return (place.clone(), Ok(None));
                }
                let resp = regenschirm_core::provider::alerts_cached(&cache, place.lat, place.lon, &tz);
                (place.clone(), resp.map(Some))
            });
            for (saved_place, resp) in fetched {
                let Ok(resp) = resp else {
                    should_retry = true;
                    continue;
                };
                let Some(resp) = resp else { continue; };
                if resp.civil_failed { should_retry = true; }
                let saved_key = notifications::place_id(saved_place.lat, saved_place.lon);
                let (saved_events, seen) = notifications::check_saved_place_alerts(
                    &resp, &settings, &units, Utc::now(), &saved_key,
                    &saved_place.name, &notified_alerts,
                );
                events.extend(saved_events);
                notified_alerts = seen;
            }
        }
        FfiNotificationCheckResult {
            events: events.into_iter().map(|e| FfiNotificationEvent {
                channel: e.channel.into(), id: e.id, title: e.title, body: e.body,
                high_priority: e.high_priority,
            }).collect(),
            notified_alerts,
            last_rain_notify,
            last_storm_notify,
            last_pollen_notify_date,
            last_aurora_notify,
            should_retry,
        }
    }

    pub fn report(&self) -> Option<FfiReport> {
        self.with_state(|s| {
            s.report.as_ref().and_then(|o| o.as_ref()).map(|r| FfiReport {
                region: r.region.clone(),
                area_name: r.area_name.clone(),
                office: r.office.clone(),
                issued: r.issued.clone(),
                headline: r.headline.clone(),
                synoptic: r.synoptic.clone(),
                warn_short: r.warn_short.clone(),
                warn_medium: r.warn_medium.clone(),
                forecasts: r.forecasts.iter().map(|f| FfiLabelValue {
                    label: f.title.clone(), value: f.text.clone(),
                }).collect(),
                share_text: regenschirm_core::report::format_share_text(r, &s.units),
            })
        })
    }

    pub fn widget_snapshot(&self, lat: f64, lon: f64, place: String, tz: String, settings: FfiAppSettings, system_language: String, clock_12h: bool, include_radar_image: bool) -> FfiWidgetSnapshot {
        self.update_settings(settings, system_language, clock_12h);
        let automatic = place.is_empty();
        self.set_location(lat, lon, place.clone(), automatic, tz.clone());
        // Widgets and watch faces refresh far more often than the sources
        // change: reuse cached answers still inside their TTL. Glance/Wear
        // timeouts are short, so fetch the rest in parallel and use a tiny
        // radar crop instead of the full configured coverage.
        let stale = self.stale_sources();
        let (units, generation) = self.with_state(|s| (s.units, s.generation));
        let need_place = automatic && !self.with_state(|s| s.place_resolved);
        let radar_frames_slot = Mutex::new(Vec::new());
        std::thread::scope(|scope| {
            if need_place {
                scope.spawn(|| { let _ = self.resolve_place(); });
            }
            if stale.current { scope.spawn(|| { let _ = self.fetch_current(); }); }
            if stale.weather { scope.spawn(|| { let _ = self.fetch_weather(); }); }
            if stale.alerts { scope.spawn(|| { let _ = self.fetch_alerts(); }); }
            if stale.sun { scope.spawn(|| { let _ = self.fetch_sun(); }); }
            if stale.air { scope.spawn(|| { let _ = self.fetch_air(); }); }
            if stale.uv { scope.spawn(|| { let _ = self.fetch_uv(); }); }
            if stale.pollen { scope.spawn(|| { let _ = self.fetch_pollen(); }); }
            scope.spawn(|| {
                let Ok((lat, lon, _)) = self.loc() else { return };
                if !regenschirm_core::provider::capabilities_for(lat, lon).storms { return; }
                if let Ok(resp) = regenschirm_core::provider::storms_local(lat, lon, Utc::now()) {
                    self.with_state(|s| if s.still_at_gen(lat, lon, generation) {
                        s.storms = Some(resp);
                        s.mark("storms");
                    });
                }
            });
            scope.spawn(|| {
                let Ok((lat, lon, tz)) = self.loc() else { return };
                if regenschirm_core::provider::resolve(lat, lon) != regenschirm_core::provider::ProviderId::Dwd {
                    let caps = regenschirm_core::provider::capabilities_for(lat, lon);
                    // Watch/widget clients only need the nowcast unless they
                    // render the scope image; do not download 24-30 PNGs.
                    // A small crop keeps the 200 px widget scope detailed; the
                    // map setting would send a much coarser national image.
                    let frames = if caps.radar && include_radar_image {
                        regenschirm_core::provider::radar_frames(lat, lon, "100km").unwrap_or_default()
                    } else {
                        RadarFrames::default()
                    };
                    let rain = if caps.rain_nowcast {
                        // Same crop as the widget frames above so the radar
                        // bodies are shared through the response cache.
                        regenschirm_core::provider::rain_nowcast(lat, lon, &tz, Utc::now(), "100km")
                            .ok()
                            .flatten()
                    } else {
                        None
                    };
                    let widget_frames = if include_radar_image {
                        let timestamps = frames.timestamps();
                        let indices = select_widget_radar_indices(&timestamps, Utc::now(), 6);
                        indices.iter().filter_map(|&index| {
                            let (ts, data) = frames.frames.get(index)?;
                            let img = match data {
                                RadarFrameData::Overlay(img) => img.clone(),
                                RadarFrameData::Png { bytes, north, south, west, east } => {
                                    radar::overlay_from_png(bytes, *north, *south, *west, *east, true)?
                                }
                                _ => return None,
                            };
                            let (w, h, rgba) = radar::downscale_rgba(&img.rgba, img.width, img.height, 200);
                            let label = api::parse_ts(ts)
                                .map(|t| units.clock(&t))
                                .unwrap_or_else(|| ts.clone());
                            Some(FfiRadarWidgetFrame {
                                label,
                                image: FfiRadarOverlayImage {
                                    width: w, height: h,
                                    north: img.north, south: img.south,
                                    west: img.west, east: img.east, rgba,
                                },
                            })
                        }).collect()
                    } else {
                        Vec::new()
                    };
                    *radar_frames_slot.lock().unwrap() = widget_frames;
                    self.with_state(|s| if s.still_at_gen(lat, lon, generation) {
                        s.radar_frames_state = (!frames.is_empty()).then_some(frames);
                        s.rain_nowcast_value = rain;
                        s.mark("radar");
                    });
                    return;
                }
                let now = chrono::Local::now();
                // Phone widgets need the 50 km scope image; Wear OS only needs
                // the cheap 20 km point samples for the rain nowcast.
                let (cache_name, distance) = if include_radar_image {
                    ("widget_radar_50km", 50_000)
                } else {
                    ("widget_radar_20km", 20_000)
                };
                let round2 = |v: f64| (v * 100.0).round() / 100.0;
                let (req_lat, req_lon) = (round2(lat), round2(lon));
                let date = floor5(now - chrono::Duration::minutes(15)).to_rfc3339();
                let last = floor5(now + chrono::Duration::hours(2)).to_rfc3339();
                let cache = self.with_state(|s| s.cache.clone());
                let resp = match cache.load::<RadarResponse>(
                    cache_name, req_lat, req_lon, ttl::RADAR_TTL_SECS as i64,
                ) {
                    Some((cached, _)) if !cached.radar.is_empty() => cached,
                    _ => match api::radar(req_lat, req_lon, distance, &date, &last, &tz) {
                        Ok(resp) => {
                            if !resp.radar.is_empty() {
                                cache.save(cache_name, req_lat, req_lon, &resp);
                            }
                            resp
                        }
                        Err(_) => return,
                    },
                };
                let samples = radar::samples_from_response(&resp, lat, lon, Utc::now());
                // Only phone widgets render the scope images; Wear OS skips the
                // Mercator decode/render entirely. Six PNG-sized 200 px frames
                // keep the Glance RemoteViews binder payload small.
                let frames = if include_radar_image {
                    let timestamps: Vec<String> = resp.radar.iter()
                        .map(|frame| frame.timestamp.clone()).collect();
                    let indices = select_widget_radar_indices(&timestamps, Utc::now(), 6);
                    resp.bbox.as_ref().map(|bbox| {
                        indices.iter().filter_map(|&index| {
                            let frame = resp.radar.get(index)?;
                            let grid = radar::decode(&frame.precipitation_5, bbox).ok()?;
                            let img = radar::render_mercator_rgba(&grid, 200)?;
                            let label = api::parse_ts(&frame.timestamp)
                                .map(|ts| units.clock(&ts))
                                .unwrap_or_else(|| frame.timestamp.clone());
                            Some(FfiRadarWidgetFrame {
                                label,
                                image: FfiRadarOverlayImage {
                                    width: img.width, height: img.height,
                                    north: img.north, south: img.south,
                                    west: img.west, east: img.east, rgba: img.rgba,
                                },
                            })
                        }).collect()
                    }).unwrap_or_default()
                } else {
                    Vec::new()
                };
                *radar_frames_slot.lock().unwrap() = frames;
                self.with_state(|s| if s.still_at_gen(lat, lon, generation) {
                    s.rain_samples = samples;
                    s.mark("radar");
                });
            });
        });
        let snap = self.snapshot();
        let radar_frames = radar_frames_slot.into_inner().unwrap();
        let radar_now = radar_frames.first().map(|f| f.image.clone());
        let warning = snap.alerts.iter().find(|a| !a.is_cancel).map(|a| {
            if a.event.is_empty() { a.headline.clone() } else { a.event.clone() }
        });
        let sunrise_text = snap.sunrise.as_deref().and_then(api::parse_ts).map(|ts| units.clock(&ts));
        let sunset_text = snap.sunset.as_deref().and_then(api::parse_ts).map(|ts| units.clock(&ts));
        let (rain_nowcast_short, storm_nowcast_short) = self.with_state(|s| {
            (
                viewmodel::nowcast_short(s.rain_nowcast().as_ref()),
                viewmodel::storm_nowcast_short(s.storm_nowcast().as_ref()),
            )
        });
        let hourly_summary = self.hourly_overview(false);
        let (aqi_label, aqi_primary, aqi_tone_hex) = self.with_state(|s| {
            let Some(air) = s.air.as_ref() else { return (None, None, None) };
            let Some(aqi) = air.current.european_aqi else { return (None, None, None) };
            let level = AqiLevel::from_aqi(aqi);
            let primary = air.current.pm2_5
                .map(|v| format!("{} · {}", tr("PM2.5"), s.units.concentration(v)))
                .or_else(|| air.current.pm10.map(|v| format!("{} · {}", tr("PM10"), s.units.concentration(v))))
                .or_else(|| air.current.ozone.map(|v| format!("{} · {}", tr("Ozone"), s.units.concentration(v))))
                .or_else(|| air.current.nitrogen_dioxide.map(|v| format!("{} · {}", tr("Nitrogen dioxide"), s.units.concentration(v))));
            (Some(tr(level.key())), primary, tone_hex(Some(tone::aqi(level))))
        });
        FfiWidgetSnapshot {
            place: snap.place.clone(),
            temp_c: snap.temp_c, temp_text: snap.temp_text.clone().unwrap_or_default(),
            icon: snap.icon.clone(),
            condition: viewmodel::condition_text(snap.condition.as_deref()),
            today_min_c: snap.today_min, today_max_c: snap.today_max,
            today_min_text: snap.today_min_text.clone(), today_max_text: snap.today_max_text.clone(),
            wind_kmh: snap.wind_kmh, gust_kmh: snap.gust_kmh,
            wind_text: snap.wind_text.clone(), gust_text: snap.gust_text.clone(),
            warning,
            rain_nowcast: snap.rain_nowcast.clone(), storm_nowcast: snap.storm_nowcast.clone(),
            rain_nowcast_short, storm_nowcast_short,
            has_rain_nowcast: snap.capabilities.rain_nowcast,
            next_hours: snap.hourly.iter().take(5).cloned().collect(),
            sunrise: snap.sunrise.clone(), sunset: snap.sunset.clone(),
            sunrise_text, sunset_text,
            uv_index: snap.uv_index, pollen_label: snap.pollen_label.clone(), aqi: snap.aqi,
            has_active_civil_alert: snap.has_active_civil_alert,
            civil_alert_headline: snap.alerts.iter()
                .find(|a| a.is_civil && !a.is_cancel)
                .map(|a| if a.headline.is_empty() { a.event.clone() } else { a.headline.clone() }),
            next_24h: snap.hourly.iter().take(24).cloned().collect(),
            hourly_summary,
            daily: snap.daily.iter().take(10).cloned().collect(),
            aqi_label, aqi_primary, aqi_tone_hex,
            radar_now,
            radar_frames,
            // Read after the fetch scope: reflects the data actually served
            // (fresh fetch or cached answer), untouched by retry backoff stamps.
            current_saved_at: self.with_state(|s| s.current_saved.unwrap_or(0)),
        }
    }

    pub fn tr(&self, msgid: String) -> String {
        tr(&msgid)
    }

    /// Format an RFC3339 timestamp in the selected 12/24-hour clock. Reads the
    /// flag without taking the state mutex so render-time calls never block.
    pub fn format_clock(&self, timestamp: String) -> String {
        let clock_12h = self.clock_12h.load(Ordering::Relaxed);
        api::parse_ts(&timestamp)
            .map(|ts| crate::units::format_hhmm(&ts.format("%H:%M").to_string(), clock_12h))
            .unwrap_or(timestamp)
    }
}


/// Free functions so `SettingsRepository` tile/pollen mutations go through core.
#[uniffi::export]
pub fn toggle_tile_visibility(settings: FfiAppSettings, key: String) -> FfiAppSettings {
    let mut s: AppSettings = settings.into();
    s.toggle_tile_visibility(&key);
    (&s).into()
}

#[uniffi::export]
pub fn toggle_tile_pin(settings: FfiAppSettings, key: String) -> FfiAppSettings {
    let mut s: AppSettings = settings.into();
    s.toggle_tile_pin(&key);
    (&s).into()
}

#[uniffi::export]
pub fn toggle_pollen_filter(settings: FfiAppSettings, kind_key: String) -> FfiAppSettings {
    let mut s: AppSettings = settings.into();
    if let Some(kind) = PollenKind::from_key(&kind_key) {
        s.toggle_pollen_filter(kind);
    }
    (&s).into()
}

#[uniffi::export]
pub fn reset_tiles(settings: FfiAppSettings) -> FfiAppSettings {
    let mut s: AppSettings = settings.into();
    s.reset_tiles();
    (&s).into()
}

#[uniffi::export]
pub fn default_settings() -> FfiAppSettings {
    (&AppSettings::default()).into()
}

/// Format a stored place for display (used by the Android settings/search UI
/// and saved places).
#[uniffi::export]
pub fn format_place_name(raw: String, show_state: bool, show_country: bool) -> String {
    location::format_place(&raw, None, None, show_state, show_country)
}

#[uniffi::export]
pub fn add_saved_place(saved_json: String, name: String, lat: f64, lon: f64) -> String {
    let mut list = location::parse_saved(&saved_json);
    location::add_saved(&mut list, SavedLocation { name, lat, lon });
    location::serialize_saved(&list)
}

#[uniffi::export]
pub fn remove_saved_place(saved_json: String, lat: f64, lon: f64) -> String {
    let mut list = location::parse_saved(&saved_json);
    location::remove_saved(&mut list, &SavedLocation { name: String::new(), lat, lon });
    location::serialize_saved(&list)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The core language is process-global; parallel tests must not race it.
    static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn lock() -> std::sync::MutexGuard<'static, ()> {
        TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn test_client() -> Arc<RegenschirmClient> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "regenschirm-ffi-test-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        RegenschirmClient::new(dir.to_string_lossy().into_owned())
    }

    #[test]
    fn horizon_extension_setting_and_capability_round_trip() {
        let mut settings = FfiAppSettings::from(&AppSettings::default());
        assert!(settings.horizon_extend, "extension is on by default");
        settings.horizon_extend = false;
        let core: AppSettings = settings.clone().into();
        assert!(!core.horizon_extend);
        assert!(!FfiAppSettings::from(&core).horizon_extend);

        let austria = FfiCapabilities::from(regenschirm_core::provider::capabilities_for(48.2, 16.37));
        assert!(austria.horizon_extend);
        let germany = FfiCapabilities::from(regenschirm_core::provider::capabilities_for(52.52, 13.405));
        assert!(!germany.horizon_extend);
    }

    #[test]
    fn today_range_uses_the_place_day_not_the_device_day() {
        let client = test_client();
        let now = Utc::now();
        let ny = chrono::FixedOffset::east_opt(-5 * 3600).unwrap();
        let ts = |delta_min: i64| (now + chrono::Duration::minutes(delta_min)).with_timezone(&ny).to_rfc3339();
        let record = |timestamp: String, temperature: f64| api::WeatherRecord {
            timestamp, temperature: Some(temperature), precipitation: None,
            precipitation_probability: None, relative_humidity: None,
            condition: None, icon: None, solar: None, sunshine: None,
            wind_speed: None, wind_direction: None, wind_gust_speed: None,
        };
        let weather = api::WeatherResponse {
            weather: vec![record(ts(-60), 3.0), record(ts(48 * 60), 9.0)],
            fallback: false, days4_10_open_meteo: false, daily: Vec::new(),
            hourly_open_meteo: false, confidence: Vec::new(), confidence_open_meteo: false,
        };
        client.with_state(|s| { s.weather = Some(weather); });
        // The newest record at/before now (one hour ago in New York) defines today.
        assert_eq!(client.with_state(|s| s.today_range()), (Some(3.0), Some(3.0)));

        // All records in the future (first step after the current hour): fall
        // back to the oldest record's day instead of showing nothing.
        let future_weather = api::WeatherResponse {
            weather: vec![record(ts(120), 4.0), record(ts(180), 7.0)],
            fallback: false, days4_10_open_meteo: false, daily: Vec::new(),
            hourly_open_meteo: false, confidence: Vec::new(), confidence_open_meteo: false,
        };
        let oldest_date = api::parse_ts(&future_weather.weather[0].timestamp).unwrap().date_naive();
        let expected = daily::aggregate(&future_weather.weather).into_iter()
            .find(|d| d.date == oldest_date).expect("day bucket");
        client.with_state(|s| { s.weather = Some(future_weather); });
        assert_eq!(client.with_state(|s| s.today_range()), (expected.tmin, expected.tmax));
        assert!(client.with_state(|s| s.today_range()).0.is_some());

        // Daily-only providers (MeteoSwiss daily forecast without hourly rows)
        // must still supply today's range to the Now card and widgets.
        let lat = 46.948;
        let lon = 7.447;
        let today = regenschirm_core::provider::local_date(lat, lon, now);
        let daily_weather = api::WeatherResponse {
            weather: Vec::new(),
            fallback: false, days4_10_open_meteo: false,
            daily: vec![api::DailyForecast {
                date: today.to_string(),
                tmin: Some(-1.0), tmax: Some(4.0),
                precipitation: None, precipitation_q10: None, precipitation_q90: None,
                sunshine_min: None, icon: None, condition: None,
            }],
            hourly_open_meteo: false, confidence: Vec::new(), confidence_open_meteo: false,
        };
        client.with_state(|s| {
            s.lat = Some(lat);
            s.lon = Some(lon);
            s.weather = Some(daily_weather);
        });
        assert_eq!(client.with_state(|s| s.today_range()), (Some(-1.0), Some(4.0)));
    }

    #[test]
    fn horizon_switch_marks_cached_weather_stale() {
        let _guard = lock();
        let client = test_client();
        let defaults = FfiAppSettings::from(&AppSettings::default());
        client.update_settings(defaults.clone(), "de".to_string(), false);
        client.set_location(52.52, 13.405, "Berlin".into(), false, "Europe/Berlin".into());
        // Pretend the forecast was just fetched.
        client.with_state(|s| { s.fetched.insert("weather", now_epoch()); });
        assert!(!client.stale_sources().weather);
        // Any unrelated settings push leaves the forecast fresh.
        client.update_settings(defaults.clone(), "de".to_string(), false);
        assert!(!client.stale_sources().weather);
        // Flipping the switch must force a refetch instead of serving the
        // cached horizon for up to a full weather TTL.
        client.update_settings(
            FfiAppSettings { horizon_extend: false, ..defaults },
            "de".to_string(), false,
        );
        assert!(client.stale_sources().weather);
    }

    #[test]
    fn widget_radar_indices_pick_now_and_fifteen_minute_steps() {
        let start = DateTime::parse_from_rfc3339("2026-11-22T23:00:00+01:00").unwrap();
        let timestamps: Vec<String> = (0..27)
            .map(|i| (start + chrono::Duration::minutes(5 * i)).to_rfc3339())
            .collect();
        let now = DateTime::parse_from_rfc3339("2026-11-22T23:12:00+01:00")
            .unwrap().with_timezone(&Utc);
        let picks = select_widget_radar_indices(&timestamps, now, 6);
        assert_eq!(picks, vec![2, 5, 8, 11, 14, 17]);
        // Fewer frames than requested: no duplicates, just stop at the end.
        let short = select_widget_radar_indices(&timestamps[..5], now, 6);
        assert_eq!(short, vec![2]);
        assert!(select_widget_radar_indices(&[], now, 6).is_empty());
        assert!(select_widget_radar_indices(&timestamps, now, 0).is_empty());
    }

    #[test]
    fn cached_snapshot_round_trips_location() {
        let _guard = lock();
        let client = test_client();
        client.update_settings(FfiAppSettings::from(&AppSettings::default()), "de".to_string(), false);
        assert_eq!(client.tr("About Regenschirm".into()), "Über Regenschirm");
        let empty = client.snapshot();
        assert!(empty.alerts.is_empty() && empty.hourly.is_empty() && empty.daily.is_empty());
        assert!(empty.sources.is_empty(), "no place = no sources: {:?}", empty.sources);
        assert!(client.fetch_current().is_err(), "no location yet");
        let snap = client.set_location(52.52, 13.405, "Berlin".into(), false, "Europe/Berlin".into());
        assert_eq!(snap.place, "Berlin");
        assert!(snap.sources.iter().any(|s| s.name.contains("DWD")), "DWD expected: {:?}", snap.sources);
        let ny = client.set_location(40.71, -74.006, "New York".into(), false, "America/New_York".into());
        assert!(ny.sources.iter().any(|s| s.name.contains("National Weather Service")), "{:?}", ny.sources);
        assert!(!ny.sources.iter().any(|s| s.name.contains("DWD")), "{:?}", ny.sources);
        let sthlm = client.set_location(59.33, 18.07, "Stockholm".into(), false, "Europe/Berlin".into());
        assert!(sthlm.sources.iter().any(|s| s.name.contains("SMHI")), "{:?}", sthlm.sources);
        assert!(!sthlm.sources.iter().any(|s| s.name.contains("DWD")), "{:?}", sthlm.sources);
        assert!(client.stale_sources().current, "nothing fetched yet");
        assert!(client.radar_frames().is_empty());
        assert!(client.render_radar_frame(0, 64).is_none());
        // A new location must not keep the old city's name or cached dashboard.
        let moved = client.set_location(48.14, 11.58, "München".into(), false, "Europe/Berlin".into());
        assert_eq!(moved.place, "München");
        assert!(moved.hourly.is_empty() && moved.alerts.is_empty());
    }

    #[test]
    fn cached_alerts_fill_the_automatic_place_and_count_as_fresh() {
        let _guard = lock();
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "regenschirm-ffi-cache-test-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = Cache::new(dir.clone());
        cache.save("alerts", 52.52, 13.405, &AlertsResponse {
            alerts: Vec::new(),
            location: Some(api::PlaceLocation {
                name: Some("Berl. - Mitte".into()),
                state: Some("Berlin".into()),
                warn_cell_id: None,
            }),
            civil_failed: false,
        });
        let client = RegenschirmClient::new(dir.to_string_lossy().into_owned());
        let snap = client.set_location(52.52, 13.405, String::new(), true, "Europe/Berlin".into());
        assert_eq!(snap.place, "Berl.");
        assert!(!client.stale_sources().alerts, "cached alerts are inside their TTL");
        let mut settings = FfiAppSettings::from(&AppSettings::default());
        settings.show_state = true;
        client.update_settings(settings, "de".to_string(), false);
        assert_eq!(client.snapshot().place, "Berl., Berlin", "state is opt-in");
        // A resolved main place name is formatted with the region/country options.
        {
            let mut state = client.state.lock().unwrap();
            state.place = "Bielefeld".into();
            state.place_state = Some("Nordrhein-Westfalen".into());
            state.place_country = Some("Deutschland".into());
            state.place_resolved = true;
        }
        let mut settings = FfiAppSettings::from(&AppSettings::default());
        settings.show_state = false;
        settings.show_country = false;
        client.update_settings(settings, "de".to_string(), false);
        assert_eq!(client.snapshot().place, "Bielefeld");
        let mut settings = FfiAppSettings::from(&AppSettings::default());
        settings.show_state = true;
        settings.show_country = true;
        client.update_settings(settings, "de".to_string(), false);
        assert_eq!(client.snapshot().place, "Bielefeld, Nordrhein-Westfalen, Deutschland");
        // A manual name with a state and country is cleaned up for display.
        let snap = client.set_location(52.0, 8.5, "Bielefeld, Nordrhein-Westfalen, Deutschland".into(), false, "Europe/Berlin".into());
        assert_eq!(snap.place, "Bielefeld, Nordrhein-Westfalen, Deutschland");
        let mut settings = FfiAppSettings::from(&AppSettings::default());
        settings.show_state = false;
        settings.show_country = false;
        client.update_settings(settings, "de".to_string(), false);
        assert_eq!(client.snapshot().place, "Bielefeld");
        // Moving away clears the cached place and dashboard.
        let moved = client.set_location(48.14, 11.58, String::new(), true, "Europe/Berlin".into());
        assert_eq!(moved.place, "");
        assert!(moved.alerts.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cached_meteoalarm_feed_loads_offline_for_the_new_point() {
        let _guard = lock();
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "regenschirm-ffi-feed-cache-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = Cache::new(dir.clone());
        let xml = include_str!("../../../tests/fixtures/meteoalarm_italy.xml").to_string();
        cache.save_named("meteoalarm_feed_IT", &xml);
        let client = RegenschirmClient::new(dir.to_string_lossy().into_owned());
        client.set_location(42.612, 11.734, String::new(), true, "Europe/Rome".into());
        assert!(!client.stale_sources().alerts, "cached feed is inside its TTL");
        client.with_state(|s| {
            let alerts = s.alerts.as_ref().expect("cached MeteoAlarm feed loaded");
            assert!(!alerts.alerts.is_empty());
            assert!(alerts.alerts.iter().all(|a| {
                a.area_desc.as_deref().unwrap_or("").contains("Lazio")
            }));
        });
        // A slightly different fix re-filters the same country feed.
        client.set_location(42.614, 11.726, String::new(), true, "Europe/Rome".into());
        client.with_state(|s| {
            let alerts = s.alerts.as_ref().expect("cached feed loaded for new point");
            assert!(!alerts.alerts.is_empty());
            assert!(alerts.alerts.iter().all(|a| {
                a.area_desc.as_deref().unwrap_or("").contains("Toscana")
            }));
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn warning_popup_keeps_the_local_onset_timezone() {
        let _guard = lock();
        let client = test_client();
        let onset = (Utc::now() + chrono::Duration::days(2))
            .with_timezone(&FixedOffset::east_opt(3600).unwrap());
        let area = regenschirm_core::warning_map::WarningArea {
            event: "Wind".into(),
            severity: "moderate".into(),
            color: (1.0, 0.8, 0.0),
            headline: "Wind".into(),
            description: String::new(),
            instruction: None,
            onset: Some(onset.to_rfc3339()),
            expires: None,
            polygons: vec![regenschirm_core::warning_map::WarningPoly {
                bbox: (41.0, 42.0, 12.0, 13.0),
                rings: vec![vec![
                    (41.0, 12.0), (41.0, 13.0), (42.0, 13.0), (42.0, 12.0), (41.0, 12.0),
                ]],
            }],
            hit_iso: None,
            hit_emma_ids: Vec::new(),
        };
        client.with_state(|s| {
            s.units = Units::from_keys("c", "kmh", "hpa", "mm", "m", false, false);
            s.warning_map = Some(WarningMap { areas: vec![area] });
        });
        let popup = client.hit_test_warning(41.5, 12.5).expect("popup");
        let (local, utc) = client.with_state(|s| {
            (s.units.clock(&onset), s.units.clock(&onset.with_timezone(&Utc).fixed_offset()))
        });
        assert!(popup.validity.contains(&local), "{} should contain {local}", popup.validity);
        assert_ne!(local, utc);
        assert!(!popup.validity.contains(&utc), "{} must not use UTC {utc}", popup.validity);
    }

    #[test]
    fn cached_legacy_nina_alert_without_url_loads_offline() {
        let _guard = lock();
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "regenschirm-ffi-nina-cache-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = Cache::new(dir.clone());
        let alert = api::Alert {
            id: 42,
            severity: Some("severe".into()),
            onset: (Utc::now() - chrono::Duration::hours(1)).to_rfc3339(),
            expires: Some((Utc::now() + chrono::Duration::hours(6)).to_rfc3339()),
            event_de: Some("Gefahrstoffausbreitung".into()),
            event_en: Some("Hazardous material release".into()),
            headline_de: Some("Gefahrstoffausbreitung – Lüften Sie nicht".into()),
            headline_en: Some("Hazardous material release – do not ventilate".into()),
            description_de: Some("Fenster und Türen geschlossen halten.".into()),
            description_en: None,
            instruction_de: None,
            instruction_en: None,
            source: AlertSource::Nina,
            is_civil: None,
            alert_source_label: Some("NINA".into()),
            external_id: Some("mow.DE-ST-ILS-test".into()),
            area_desc: Some("Bennstedt OT Zörnitz".into()),
            sender_name: Some("Integrierte Leitstelle Saalekreis".into()),
            url: None,
            is_cancel: false,
        };
        // `url` is skipped when None, matching cache files written before the field existed.
        cache.save("alerts", 52.52, 13.405, &AlertsResponse {
            alerts: vec![alert],
            location: Some(api::PlaceLocation {
                name: Some("Berl. - Mitte".into()),
                state: Some("Berlin".into()),
                warn_cell_id: None,
            }),
            civil_failed: false,
        });
        let client = RegenschirmClient::new(dir.to_string_lossy().into_owned());
        let snap = client.set_location(52.52, 13.405, String::new(), true, "Europe/Berlin".into());
        assert_eq!(snap.alerts.len(), 1, "legacy NINA alert must load offline");
        assert!(snap.alerts[0].is_civil);
        assert_eq!(snap.alerts[0].source_label, "NINA");
        assert!(snap.alerts[0].url.is_none());
        assert!(!client.stale_sources().alerts, "cached alerts are inside their TTL");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn format_place_name_matches_the_snapshot_rule() {
        let _guard = lock();
        assert_eq!(
            format_place_name("Bielefeld, Nordrhein-Westfalen, Deutschland".into(), false, false),
            "Bielefeld"
        );
        assert_eq!(
            format_place_name("Bielefeld, Nordrhein-Westfalen, Deutschland".into(), true, false),
            "Bielefeld, Nordrhein-Westfalen"
        );
        assert_eq!(
            format_place_name("Bielefeld, Nordrhein-Westfalen, Deutschland".into(), false, true),
            "Bielefeld, Deutschland"
        );
        assert_eq!(
            format_place_name("Bielefeld, Nordrhein-Westfalen, Deutschland".into(), true, true),
            "Bielefeld, Nordrhein-Westfalen, Deutschland"
        );
        assert_eq!(format_place_name("Wien, Österreich".into(), false, false), "Wien");
        assert_eq!(format_place_name("Wien, Österreich".into(), false, true), "Wien, Österreich");
        assert_eq!(format_place_name("Austin, Texas, United States".into(), true, false), "Austin, Texas");
    }

    #[test]
    fn stale_sources_shorten_fallback_ttl_and_respect_failure_backoff() {
        let _guard = lock();
        let client = test_client();
        client.update_settings(FfiAppSettings::from(&AppSettings::default()), "de".to_string(), false);
        client.set_location(52.52, 13.405, "Berlin".into(), false, "Europe/Berlin".into());
        {
            let mut state = client.state.lock().unwrap();
            let mut weather = api::WeatherResponse {
                weather: Vec::new(), fallback: true, days4_10_open_meteo: false, daily: Vec::new(), hourly_open_meteo: false, confidence: Vec::new(), confidence_open_meteo: false,
            };
            weather.fallback = true;
            state.current = Some(CurrentResponse {
                weather: api::CurrentWeather {
                    timestamp: "2026-12-14T10:00:00+01:00".into(),
                    source_id: None, icon: None, condition: None, temperature: None,
                    dew_point: None, relative_humidity: None, pressure_msl: None,
                    visibility: None, cloud_cover: None, precipitation_60: None,
                    sunshine_60: None, solar_60: None, wind_speed_10: None,
                    wind_direction_10: None, wind_gust_speed_10: None,
                },
                sources: Vec::new(),
                fallback: true,
            });
            state.weather = Some(weather);
            state.mark("current");
            state.mark("weather");
        }
        // Inside the shorter fallback window (180 s) neither is stale yet.
        {
            let mut state = client.state.lock().unwrap();
            let recent = now_epoch() - 200;
            state.fetched.insert("current", recent);
            state.fetched.insert("weather", recent);
        }
        let stale = client.stale_sources();
        assert!(stale.current, "200 s > 180 s fallback TTL");
        assert!(stale.weather, "200 s > 180 s fallback TTL");
        {
            let mut state = client.state.lock().unwrap();
            let recent = now_epoch() - 30;
            state.fetched.insert("current", recent);
            state.fetched.insert("weather", recent);
        }
        let stale = client.stale_sources();
        assert!(!stale.current && !stale.weather);
        // A failed alerts fetch is backed off instead of staying stale forever.
        {
            let mut state = client.state.lock().unwrap();
            state.mark_retry("alerts", ttl::ALERTS_TTL_SECS);
        }
        assert!(!client.stale_sources().alerts);
    }

    #[test]
    fn resolve_place_skips_manual_and_backed_off_locations() {
        let _guard = lock();
        let client = test_client();
        client.update_settings(FfiAppSettings::from(&AppSettings::default()), "en".into(), false);
        client.set_location(52.52, 13.405, "Berlin".into(), false, "Europe/Berlin".into());
        // Manual cities carry their own name: no reverse geocoding request.
        let started = std::time::Instant::now();
        client.resolve_place().expect("manual place is already resolved");
        assert!(started.elapsed() < std::time::Duration::from_secs(1));

        // An automatic place waiting on a failed lookup is skipped during backoff.
        {
            let mut state = client.state.lock().unwrap();
            state.automatic = true;
            state.place_resolved = false;
            state.mark_retry("place", ttl::ALERTS_TTL_SECS);
        }
        let started = std::time::Instant::now();
        client.resolve_place().expect("backoff skips the request");
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
    }

    #[test]
    fn format_clock_follows_the_clock_setting() {
        let _guard = lock();
        let client = test_client();
        let mut settings = default_settings();
        settings.language = "en".into();
        client.update_settings(settings.clone(), "en".to_string(), false);
        assert_eq!(client.format_clock("2026-12-02T14:05:00+01:00".into()), "14:05");
        client.update_settings(settings, "en".to_string(), true);
        assert_eq!(client.format_clock("2026-12-02T14:05:00+01:00".into()), "2:05 PM");
        assert_eq!(client.format_clock("not a date".into()), "not a date");
    }

    #[test]
    fn saved_places_round_trip_through_ffi() {
        let _guard = lock();
        let json = add_saved_place("[]".into(), "Berlin".into(), 52.52, 13.405);
        let json = add_saved_place(json, "Hamburg".into(), 53.55, 9.99);
        let list: Vec<SavedLocation> = location::parse_saved(&json);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "Hamburg");
        let json = remove_saved_place(json, 52.52, 13.405);
        let list: Vec<SavedLocation> = location::parse_saved(&json);
        assert_eq!(list, vec![SavedLocation { name: "Hamburg".into(), lat: 53.55, lon: 9.99 }]);
    }

    #[test]
    fn sun_and_cloud_tiles_carry_tone_and_alpha() {
        let _guard = lock();
        let client = test_client();
        client.update_settings(FfiAppSettings::from(&AppSettings::default()), "en".to_string(), false);
        client.set_location(52.52, 13.405, "Berlin".into(), false, "Europe/Berlin".into());
        {
            let mut state = client.state.lock().unwrap();
            state.sun = Some(SunResponse {
                sunrise: Some("2026-06-21T05:00:00+02:00".into()),
                sunset: Some("2026-06-21T21:30:00+02:00".into()),
                day_length: Some(59_400),
                civil_twilight_begin: None,
                civil_twilight_end: None,
                moon_phase: None,
                moon_illumination: None,
            });
            state.current = Some(CurrentResponse {
                weather: api::CurrentWeather {
                    timestamp: "2026-06-21T12:00:00+02:00".into(),
                    source_id: None,
                    icon: None,
                    condition: None,
                    temperature: None,
                    dew_point: None,
                    relative_humidity: None,
                    pressure_msl: None,
                    visibility: None,
                    cloud_cover: Some(50.0),
                    precipitation_60: None,
                    sunshine_60: None,
                    solar_60: None,
                    wind_speed_10: None,
                    wind_direction_10: None,
                    wind_gust_speed_10: None,
                },
                sources: Vec::new(),
                fallback: false,
            });
        }
        let snap = client.snapshot();
        let sun_tile = snap.tiles.iter().find(|t| t.kind == FfiMetricKind::Sun)
            .expect("sun tile");
        assert!(sun_tile.tone_hex.is_some(), "sun tile needs a tone_hex");
        assert!(sun_tile.tone_alpha.is_some_and(|a| a > 0.0), "sun tile needs a tone_alpha");
        let cloud_tile = snap.tiles.iter().find(|t| t.kind == FfiMetricKind::CloudCover)
            .expect("cloud tile");
        assert_eq!(cloud_tile.tone_hex.as_deref(), Some("#4e99c2"));
        assert_eq!(cloud_tile.tone_alpha, Some(0.18));
    }

    #[test]
    fn sunshine_detail_converts_solar_energy_to_watts() {
        let _guard = lock();
        let client = test_client();
        client.update_settings(FfiAppSettings::from(&AppSettings::default()), "en".to_string(), false);
        client.set_location(52.52, 13.405, "Berlin".into(), false, "Europe/Berlin".into());
        {
            let mut state = client.state.lock().unwrap();
            state.current = Some(CurrentResponse {
                weather: api::CurrentWeather {
                    timestamp: "2026-06-21T12:00:00+02:00".into(),
                    source_id: None,
                    icon: None,
                    condition: None,
                    temperature: Some(21.0),
                    dew_point: None,
                    relative_humidity: None,
                    pressure_msl: None,
                    visibility: None,
                    cloud_cover: None,
                    precipitation_60: None,
                    sunshine_60: Some(60.0),
                    solar_60: Some(0.65),
                    wind_speed_10: None,
                    wind_direction_10: None,
                    wind_gust_speed_10: None,
                },
                sources: Vec::new(),
                fallback: false,
            });
        }
        let detail = client.metric_detail(FfiMetricKind::Sunshine).expect("sunshine detail");
        assert!(
            detail.current_rows.iter().any(|row| row.value == "650 W/m²"),
            "{:?}",
            detail.current_rows
        );
    }

    #[test]
    fn tile_toggles_go_through_core() {
        let _guard = lock();
        let settings = default_settings();
        assert_eq!(settings.pinned_tiles, vec!["wind", "humidity", "uv-index"]);
        let hidden = toggle_tile_visibility(settings, "wind".into());
        assert!(hidden.hidden_tiles.contains(&"wind".to_string()));
        assert!(!hidden.pinned_tiles.contains(&"wind".to_string()), "hiding unpins");
        let pinned = toggle_tile_pin(hidden, "moon".into());
        assert!(pinned.pinned_tiles.contains(&"moon".to_string()));
        let reset = reset_tiles(pinned);
        assert!(reset.hidden_tiles.is_empty());
        assert_eq!(reset.pinned_tiles, vec!["wind", "humidity", "uv-index"]);
    }
    #[test]
    fn aurora_confidence_and_climate_flow_into_the_snapshot() {
        let _guard = lock();
        let client = test_client();
        let mut settings = FfiAppSettings::from(&AppSettings::default());
        settings.confidence_band = true;
        client.update_settings(settings, "en".to_string(), false);
        client.set_location(52.52, 13.405, "Berlin".into(), false, "Europe/Berlin".into());
        let normals = regenschirm_core::climate::Normals {
            mean: vec![Some(1.0); 365],
        };
        let local_now = chrono::Local::now();
        let stamp = local_now.format("%Y-%m-%dT%H:00:00%:z").to_string();
        let report = regenschirm_core::aurora::build_report(
            Some(60.0),
            Some(4.5),
            vec![regenschirm_core::aurora::KpDay { date: "2026-12-15".into(), max_kp: 4.5 }],
            1.0,
            Some(10.0),
        );
        {
            let mut state = client.state.lock().unwrap();
            state.aurora = Some(report.clone());
            state.climate = Some(normals);
            let mut weather = api::WeatherResponse {
                weather: vec![api::WeatherRecord {
                    timestamp: stamp.clone(),
                    temperature: Some(3.0), precipitation: None,
                    precipitation_probability: None, relative_humidity: None,
                    condition: None, icon: None, solar: None, sunshine: None,
                    wind_speed: None, wind_direction: None, wind_gust_speed: None,
                }],
                fallback: false, days4_10_open_meteo: false, daily: Vec::new(),
                hourly_open_meteo: false,
                confidence: vec![regenschirm_core::confidence::ConfidencePoint {
                    timestamp: stamp.clone(), p10: 1.5, p90: 5.5,
                }],
                confidence_open_meteo: true,
            };
            weather.weather[0].temperature = Some(3.0);
            state.weather = Some(weather);
        }
        let snap = client.snapshot();
        let aurora = snap.tiles.iter().find(|t| t.kind == FfiMetricKind::Aurora)
            .expect("aurora tile");
        assert_eq!(aurora.value, "56 %");
        assert!(aurora.sub.as_deref().is_some_and(|s| s.contains("Kp 4.5")));
        assert!(!snap.hourly.is_empty());
        assert_eq!(snap.hourly[0].temp_p10_c, Some(1.5));
        assert_eq!(snap.hourly[0].temp_p90_c, Some(5.5));
        // Today's forecast mean 3.0 °C vs normal 1.0 °C.
        assert!(snap.climate_line.as_deref().is_some_and(|l| l.contains("2.0 °C warmer")), "{:?}", snap.climate_line);
        assert!(snap.sources.iter().any(|s| s.name.contains("NOAA SWPC")));
        assert!(snap.sources.iter().any(|s| s.name.contains("Open-Meteo")));
        // Disabling the confidence band hides it without refetching the API.
        let mut settings = default_settings();
        settings.language = "en".into();
        settings.confidence_band = false;
        client.update_settings(settings, "en".to_string(), false);
        let snap = client.snapshot();
        assert_eq!(snap.hourly[0].temp_p10_c, None);
        let detail = client.metric_detail(FfiMetricKind::Aurora).expect("aurora detail");
        assert!(detail.current_rows.iter().any(|r| r.label == "OVATION probability"));
    }

    #[test]
    fn compare_places_reads_preview_cache_through_ffi() {
        let _guard = lock();
        let client = test_client();
        let mut settings = default_settings();
        settings.saved_locations = add_saved_place(
            add_saved_place("[]".into(), "Hamburg".into(), 53.55, 9.99),
            "Berlin".into(), 52.52, 13.405,
        );
        client.update_settings(settings, "en".to_string(), false);
        client.set_location(52.52, 13.405, "Berlin".into(), false, "Europe/Berlin".into());
        {
            let state = client.state.lock().unwrap();
            state.cache.save("current", 52.52, 13.405, &CurrentResponse {
                weather: api::CurrentWeather {
                    timestamp: "2026-12-15T12:00:00+01:00".into(),
                    source_id: None, icon: Some("cloudy".into()), condition: Some("dry".into()),
                    temperature: Some(5.0), dew_point: None, relative_humidity: None,
                    pressure_msl: None, visibility: None, cloud_cover: None,
                    precipitation_60: None, sunshine_60: None, solar_60: None,
                    wind_speed_10: None, wind_direction_10: None, wind_gust_speed_10: None,
                },
                sources: Vec::new(), fallback: false,
            });
            state.cache.save("current", 53.55, 9.99, &CurrentResponse {
                weather: api::CurrentWeather {
                    timestamp: "2026-12-15T12:00:00+01:00".into(),
                    source_id: None, icon: Some("rain".into()), condition: Some("rain".into()),
                    temperature: Some(7.0), dew_point: None, relative_humidity: None,
                    pressure_msl: None, visibility: None, cloud_cover: None,
                    precipitation_60: None, sunshine_60: None, solar_60: None,
                    wind_speed_10: None, wind_direction_10: None, wind_gust_speed_10: None,
                },
                sources: Vec::new(), fallback: false,
            });
        }
        let rows = client.compare_places(false);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].name, "Berlin");
        assert_eq!(rows[0].temp_text.as_deref(), Some("5.0 °C"));
        assert_eq!(rows[0].condition.as_deref(), Some("Dry"));
        assert_eq!(rows[1].name, "Hamburg");
        assert_eq!(rows[1].temp_text.as_deref(), Some("7.0 °C"));
        assert_eq!(rows[1].condition.as_deref(), Some("Rain"));
    }

    #[test]
    fn generation_guard_rejects_superseded_location_and_setting_fetches() {
        let _guard = lock();
        let client = test_client();
        client.set_location(52.52, 13.405, "Berlin".into(), false, "Europe/Berlin".into());
        let (_, _, _, stale_gen) = client.loc_gen().unwrap();
        assert!(client.with_state(|s| s.still_at_gen(52.52, 13.405, stale_gen)));

        // A setting that changes what the forecast returns invalidates forecast
        // fetches but not the location generation (a location load must survive).
        let settings_gen = client.with_state(|s| s.settings_generation);
        let mut settings = FfiAppSettings::from(&AppSettings::default());
        settings.confidence_band = !settings.confidence_band;
        client.update_settings(settings.clone(), "en".into(), false);
        assert!(client.with_state(|s| s.still_at_gen(52.52, 13.405, stale_gen)));
        assert!(client.with_state(|s| s.settings_generation != settings_gen));

        // An unrelated setting (tile visibility) changes neither generation.
        let (_, _, _, current_gen) = client.loc_gen().unwrap();
        let settings_gen = client.with_state(|s| s.settings_generation);
        settings.hidden_tiles.push("wind".into());
        client.update_settings(settings, "en".into(), false);
        assert!(client.with_state(|s| s.still_at_gen(52.52, 13.405, current_gen)));
        assert!(client.with_state(|s| s.settings_generation == settings_gen));

        // A new location invalidates fetches for the old one.
        client.set_location(48.14, 11.58, "Munich".into(), false, "Europe/Berlin".into());
        assert!(!client.with_state(|s| s.still_at_gen(52.52, 13.405, current_gen)));

        // Invalid coordinates clear the location instead of storing it.
        client.set_location(f64::NAN, 13.405, "Nowhere".into(), false, "Europe/Berlin".into());
        assert!(client.snapshot().place.is_empty());
        assert!(client.loc().is_err());
    }

}
