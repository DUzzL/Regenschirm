//! Free exported functions operating on settings and saved places.

use crate::settings::FfiAppSettings;
use regenschirm_core::location::{self, SavedLocation};
use regenschirm_core::pollen::PollenKind;
use regenschirm_core::settings::AppSettings;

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
