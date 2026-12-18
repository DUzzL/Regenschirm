//! Which Regenschirm features each provider can honestly serve.

use super::{geo, meteoalarm, resolve, ProviderId};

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
    /// Lightning/storm data can be drawn on the map even without radar.
    pub lightning_map: bool,
    pub history: bool,
    pub report: bool,
    pub pollen: bool,
    pub biowetter: bool,
    pub fire_danger: bool,
    /// The provider's WMS serves raster map layers as PNG (DWD satellite).
    pub map_layers: bool,
    /// River gauge data is available (PEGELONLINE, Germany).
    pub flood: bool,
    /// The outlook can optionally be extended to 10 days from Open-Meteo
    /// (short national horizons: Austria, Denmark).
    pub horizon_extend: bool,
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
            lightning_map: false,
            history: false,
            report: false,
            pollen: false,
            biowetter: false,
            fire_danger: false,
            map_layers: false,
            flood: false,
            horizon_extend: false,
        }
    }
}

impl Capabilities {
    /// The map section carries any layer: radar frames, warning polygons or
    /// lightning. Frontends gate the whole map section on this.
    pub fn has_map(self) -> bool {
        self.radar || self.warning_map || self.lightning_map || self.map_layers
    }
}

pub fn capabilities_for(lat: f64, lon: f64) -> Capabilities {
    let id = resolve(lat, lon);
    let mut caps = capabilities(id);
    // MeteoAlarm fills the warning gap only where that country has a feed
    // (Denmark yes, Greenland no; the Open-Meteo fallback only in Europe).
    if matches!(id, ProviderId::Dmi | ProviderId::OpenMeteo) {
        let has_feed = geo::country_code(lat, lon)
            .and_then(meteoalarm::feed_slug)
            .is_some();
        caps.warnings = has_feed;
        caps.warning_map = has_feed;
    }
    // River gauges: Environment Agency in Great Britain and Vigicrues/Hub'Eau
    // in France (both use the Open-Meteo fallback).
    if id == ProviderId::OpenMeteo
        && matches!(geo::country_code(lat, lon), Some("GB") | Some("FR"))
    {
        caps.flood = true;
    }
    caps
}

pub fn capabilities(id: ProviderId) -> Capabilities {
    match id {
        ProviderId::Dwd => Capabilities {
            station: true, forecast_days: 10, radar: true,
            rain_nowcast: true, warnings: true,
            warning_map: true, civil_alerts: true, storms: true,
            lightning_map: true,
            history: true, report: true, pollen: true, biowetter: true,
            fire_danger: true, map_layers: true, flood: true, horizon_extend: false,
        },
        ProviderId::OpenMeteo => Capabilities {
            station: false, forecast_days: 10, radar: false,
            rain_nowcast: false, warnings: false,
            warning_map: false, civil_alerts: false, storms: false,
            lightning_map: false,
            history: true, report: false, pollen: false, biowetter: false,
            fire_danger: false, map_layers: false, flood: false, horizon_extend: false,
        },
        ProviderId::GeoSphere => Capabilities {
            station: true, forecast_days: 3, radar: false,
            rain_nowcast: true, warnings: true,
            warning_map: true, civil_alerts: false, storms: false,
            lightning_map: false,
            history: true, report: false, pollen: false, biowetter: false,
            fire_danger: false, map_layers: false, flood: false, horizon_extend: true,
        },
        ProviderId::Smhi => Capabilities {
            station: true, forecast_days: 10, radar: true,
            rain_nowcast: false, warnings: true,
            warning_map: true, civil_alerts: true, storms: false,
            lightning_map: false,
            history: false, report: false, pollen: false, biowetter: false,
            fire_danger: true, map_layers: false, flood: false, horizon_extend: false,
        },
        ProviderId::Nws => Capabilities {
            station: true, forecast_days: 7, radar: true,
            rain_nowcast: false, warnings: true,
            warning_map: true, civil_alerts: true, storms: false,
            lightning_map: false,
            history: true, report: true, pollen: false, biowetter: false,
            fire_danger: false, map_layers: false, flood: true, horizon_extend: false,
        },
        ProviderId::Eccc => Capabilities {
            station: true, forecast_days: 7, radar: true,
            rain_nowcast: true, warnings: true,
            warning_map: true, civil_alerts: false, storms: false,
            lightning_map: false,
            history: true, report: true, pollen: false, biowetter: false,
            fire_danger: false, map_layers: false, flood: false, horizon_extend: false,
        },
        ProviderId::MetNo => Capabilities {
            station: false, forecast_days: 9, radar: false,
            rain_nowcast: true, warnings: true,
            warning_map: true, civil_alerts: false, storms: false,
            lightning_map: false,
            history: false, report: false, pollen: false, biowetter: false,
            fire_danger: false, map_layers: false, flood: false, horizon_extend: false,
        },
        ProviderId::Dmi => Capabilities {
            station: true, forecast_days: 3, radar: false,
            rain_nowcast: false, warnings: false,
            warning_map: false, civil_alerts: false, storms: true,
            lightning_map: true,
            history: true, report: false, pollen: false, biowetter: false,
            fire_danger: false, map_layers: false, flood: false, horizon_extend: true,
        },
        ProviderId::Fmi => Capabilities {
            station: true, forecast_days: 10, radar: false,
            rain_nowcast: false, warnings: true,
            warning_map: true, civil_alerts: false, storms: true,
            lightning_map: true,
            history: true, report: false, pollen: false, biowetter: false,
            fire_danger: false, map_layers: false, flood: false, horizon_extend: false,
        },
        ProviderId::MeteoSwiss => Capabilities {
            station: true, forecast_days: 9, radar: false,
            rain_nowcast: false, warnings: true,
            warning_map: true, civil_alerts: false, storms: false,
            lightning_map: false,
            history: true, report: false, pollen: true, biowetter: false,
            fire_danger: false, map_layers: false, flood: false, horizon_extend: false,
        },
        ProviderId::MetEireann => Capabilities {
            station: true, forecast_days: 10, radar: false,
            rain_nowcast: false, warnings: true,
            warning_map: true, civil_alerts: false, storms: false,
            lightning_map: false,
            history: false, report: true, pollen: false, biowetter: false,
            fire_danger: false, map_layers: false, flood: false, horizon_extend: false,
        },
        ProviderId::Imgw => Capabilities {
            station: true, forecast_days: 10, radar: false,
            rain_nowcast: false, warnings: true,
            warning_map: false, civil_alerts: false, storms: false,
            lightning_map: false,
            history: false, report: false, pollen: false, biowetter: false,
            fire_danger: false, map_layers: false, flood: true, horizon_extend: false,
        },
        ProviderId::Lhmt => Capabilities {
            station: true, forecast_days: 7, radar: false,
            rain_nowcast: false, warnings: true,
            warning_map: true, civil_alerts: false, storms: false,
            lightning_map: false,
            history: true, report: false, pollen: false, biowetter: false,
            fire_danger: false, map_layers: false, flood: false, horizon_extend: false,
        },
        ProviderId::MeteoLux => Capabilities {
            station: true, forecast_days: 5, radar: false,
            rain_nowcast: false, warnings: true,
            warning_map: true, civil_alerts: false, storms: false,
            lightning_map: false,
            history: false, report: true, pollen: false, biowetter: false,
            fire_danger: false, map_layers: false, flood: false, horizon_extend: false,
        },
        ProviderId::Hko => Capabilities {
            station: true, forecast_days: 9, radar: false,
            rain_nowcast: false, warnings: true,
            warning_map: false, civil_alerts: false, storms: false,
            lightning_map: false,
            history: true, report: true, pollen: false, biowetter: false,
            fire_danger: false, map_layers: false, flood: false, horizon_extend: false,
        },
        ProviderId::Nea => Capabilities {
            station: true, forecast_days: 10, radar: false,
            rain_nowcast: true, warnings: false,
            warning_map: false, civil_alerts: false, storms: false,
            lightning_map: false,
            history: true, report: false, pollen: false, biowetter: false,
            fire_danger: false, map_layers: false, flood: false, horizon_extend: false,
        },
        ProviderId::Chmi => Capabilities {
            station: true, forecast_days: 10, radar: true,
            rain_nowcast: true, warnings: true,
            warning_map: true, civil_alerts: false, storms: false,
            lightning_map: false,
            history: true, report: true, pollen: false, biowetter: false,
            fire_danger: false, map_layers: false, flood: false, horizon_extend: false,
        },
        ProviderId::Dhmz => Capabilities {
            station: true, forecast_days: 7, radar: false,
            rain_nowcast: false, warnings: true,
            warning_map: true, civil_alerts: false, storms: false,
            lightning_map: false,
            history: false, report: false, pollen: false, biowetter: true,
            fire_danger: true, map_layers: false, flood: false, horizon_extend: false,
        },
        ProviderId::Arso => Capabilities {
            station: true, forecast_days: 5, radar: true,
            rain_nowcast: false, warnings: true,
            warning_map: true, civil_alerts: false, storms: false,
            lightning_map: false,
            history: false, report: true, pollen: false, biowetter: false,
            fire_danger: false, map_layers: false, flood: false, horizon_extend: true,
        },
        ProviderId::Imo => Capabilities {
            station: true, forecast_days: 10, radar: false,
            rain_nowcast: false, warnings: true,
            warning_map: true, civil_alerts: false, storms: false,
            lightning_map: false,
            history: true, report: false, pollen: false, biowetter: false,
            fire_danger: false, map_layers: false, flood: false, horizon_extend: false,
        },
        ProviderId::Rmi => Capabilities {
            station: true, forecast_days: 10, radar: false,
            rain_nowcast: false, warnings: true,
            warning_map: true, civil_alerts: false, storms: false,
            lightning_map: false,
            history: true, report: false, pollen: false, biowetter: false,
            fire_danger: false, map_layers: false, flood: false, horizon_extend: false,
        },
        ProviderId::Ilmateenistus => Capabilities {
            station: true, forecast_days: 10, radar: false,
            rain_nowcast: false, warnings: true,
            warning_map: true, civil_alerts: false, storms: false,
            lightning_map: false,
            history: false, report: true, pollen: false, biowetter: false,
            fire_danger: false, map_layers: false, flood: false, horizon_extend: false,
        },
        ProviderId::Anm => Capabilities {
            station: true, forecast_days: 10, radar: false,
            rain_nowcast: false, warnings: true,
            warning_map: true, civil_alerts: false, storms: false,
            lightning_map: false,
            history: false, report: false, pollen: false, biowetter: false,
            fire_danger: false, map_layers: false, flood: false, horizon_extend: false,
        },
        ProviderId::Dpc => Capabilities {
            station: false, forecast_days: 10, radar: true,
            rain_nowcast: false, warnings: true,
            warning_map: true, civil_alerts: false, storms: false,
            lightning_map: false,
            history: true, report: false, pollen: false, biowetter: false,
            fire_danger: false, map_layers: false, flood: false, horizon_extend: false,
        },
    }
}
