//! App settings record crossing the FFI boundary.
//!
//! Mirrors `regenschirm_core::settings::AppSettings` field for field; the two
//! exhaustive `From` impls below make an added core field a compile error here.
//! Enum-like preferences travel as core keys (unit/language/severity strings),
//! `saved_locations` is core JSON, and the `notified_*`/`last_*` fields are
//! persisted notification bookkeeping passed in and returned by the Android
//! worker, not user-visible preferences.

use regenschirm_core::settings::AppSettings;

/// Plain UniFFI record (strings/numbers/bools only) so Kotlin can persist it
/// in DataStore and pass it back on each worker/widget call.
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

/// Boundary conversion: Kotlin sends a complete snapshot back, so values are
/// taken as-is without validation here; unknown enum keys are interpreted by
/// core consumers.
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
