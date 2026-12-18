//! Weather-provider routing: which national service (or the Open-Meteo
//! fallback) serves a location, and which Regenschirm features it can
//! honestly provide there. Frontends gate fetches and UI on
//! `Capabilities` instead of guessing from missing data.

pub mod anm;
pub mod arso;
pub mod chmi;
pub mod dhmz;
pub mod dmi;
pub mod dpc;
pub mod dwd;
pub mod eccc;
pub mod ilmateenistus;
pub mod imo;
pub mod rmi;
pub(crate) mod emma;
pub mod fmi;
pub mod meteoswiss;
pub mod met_eireann;
pub mod imgw;
pub mod ie_counties_data;
pub mod pl_divisions_data;
pub mod geo;
pub mod geo_data;
pub(crate) mod geo_eu_data;
pub mod geosphere;
pub mod hko;
pub(crate) mod http_cache;
pub mod lhmt;
pub mod metno;
pub(crate) mod meteoalarm;
pub mod meteolux;
pub mod nea;
pub mod nws;
pub mod open_meteo;
pub(crate) mod projection;
pub(crate) mod xml;
pub mod smhi;

pub use crate::api::reset_brightsky_backoff;

/// German places use German local time regardless of the device time zone:
/// Bright Sky timestamps and daily grouping depend on it.
const DWD_TZ: &str = "Europe/Berlin";

fn dwd_day_window(now: DateTime<Utc>) -> (String, String) {
    let current_offset = zone_minutes(60, is_eu_dst(now));
    let local_date = now.with_timezone(&current_offset).date_naive();
    // Use the offset in effect at local midnight: on the autumn DST changeover
    // day midnight is still summer time even though `now` may already be winter.
    let midnight_utc_guess = local_date.and_hms_opt(0, 0, 0).expect("midnight").and_utc();
    let offset = zone_minutes(60, is_eu_dst(midnight_utc_guess));
    let start = local_date
        .and_hms_opt(0, 0, 0)
        .and_then(|naive| naive.and_local_timezone(offset).single())
        .unwrap_or(now.with_timezone(&offset));
    (
        start.to_rfc3339(),
        (start + chrono::Duration::days(10)).to_rfc3339(),
    )
}

/// Local calendar date of a place at an instant, using the same timezone
/// rule as `place_offset`.
pub fn local_date(lat: f64, lon: f64, utc: DateTime<Utc>) -> NaiveDate {
    utc.with_timezone(&place_offset(lat, lon, utc)).date_naive()
}

/// Local UTC offset for a place at an instant, for local calculations such as
/// sun times that cannot take an offset from a provider timestamp.
pub fn place_offset(lat: f64, lon: f64, utc: DateTime<Utc>) -> FixedOffset {
    let id = resolve(lat, lon);
    match id {
        ProviderId::Dwd => zone_minutes(60, is_eu_dst(utc)),
        ProviderId::OpenMeteo => {
            if let Some(iso) = geo::country_code(lat, lon) {
                if meteoalarm::feed_slug(iso).is_some() {
                    return meteoalarm::country_offset(iso, lon, utc);
                }
            }
            // shortcut: non-European Open-Meteo places use rounded longitude
            // (up to ±0.5 h standard time, DST misses 1 h). upgrade if tz data
            // is bundled.
            let hours = (lon / 15.0).round().clamp(-12.0, 14.0) as i32;
            FixedOffset::east_opt(hours * 3600)
                .unwrap_or_else(|| FixedOffset::east_opt(0).expect("UTC"))
        }
        _ => local_offset(id, lat, lon, utc),
    }
}

/// Run `work` over `items` on at most `workers` threads and keep input order.
/// Radar providers otherwise spawn 12–30 simultaneous downloads at once.
pub fn map_ordered<T: Sync, R: Send>(
    items: &[T],
    workers: usize,
    work: impl Fn(&T) -> R + Sync,
) -> Vec<R> {
    if items.is_empty() {
        return Vec::new();
    }
    let workers = workers.max(1).min(items.len());
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results: Vec<std::sync::Mutex<Option<R>>> =
        (0..items.len()).map(|_| std::sync::Mutex::new(None)).collect();
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if i >= items.len() {
                    break;
                }
                let value = work(&items[i]);
                if let Ok(mut slot) = results[i].lock() {
                    *slot = Some(value);
                }
            });
        }
    });
    results.into_iter().filter_map(|slot| slot.into_inner().ok().flatten()).collect()
}

/// Validate a provider-supplied URL against a fixed base prefix. Rejects
/// other hosts, path traversal and backslashes so remote JSON cannot steer
/// requests to internal addresses or different paths.
pub(crate) fn trusted_provider_url(base: &str, url: &str) -> bool {
    let Some(rest) = url.strip_prefix(base) else { return false };
    rest.starts_with('/')
        && !rest.contains("..")
        && !rest.contains('\\')
        && !rest.bytes().any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
}

/// Provider-supplied path identifiers (NWS grid/station ids, IMGW gauge ids)
/// must be plain ASCII alphanumerics before they are interpolated into a URL.
pub(crate) fn valid_path_id(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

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
    MeteoSwiss,
    MetEireann,
    Imgw,
    Lhmt,
    MeteoLux,
    Hko,
    Nea,
    Chmi,
    Dhmz,
    Arso,
    Imo,
    Rmi,
    Ilmateenistus,
    Anm,
    Dpc,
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
            Self::MeteoSwiss => "meteoswiss",
            Self::MetEireann => "meteireann",
            Self::Imgw => "imgw",
            Self::Lhmt => "lhmt",
            Self::MeteoLux => "meteolux",
            Self::Hko => "hko",
            Self::Nea => "nea",
            Self::Chmi => "chmi",
            Self::Dhmz => "dhmz",
            Self::Arso => "arso",
            Self::Imo => "imo",
            Self::Rmi => "rmi",
            Self::Ilmateenistus => "ilmateenistus",
            Self::Anm => "anm",
            Self::Dpc => "dpc",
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
            Self::MeteoSwiss => "MeteoSwiss",
            Self::MetEireann => "Met Éireann",
            Self::Imgw => "IMGW-PIB",
            Self::Lhmt => "Lithuanian Hydrometeorological Service (LHMT)",
            Self::MeteoLux => "MeteoLux",
            Self::Hko => "Hong Kong Observatory",
            Self::Nea => "National Environment Agency / MSS (Singapore)",
            Self::Chmi => "Czech Hydrometeorological Institute (ČHMÚ)",
            Self::Dhmz => "Croatian Meteorological and Hydrological Service (DHMZ)",
            Self::Arso => "Slovenian Environment Agency (ARSO)",
            Self::Imo => "Icelandic Meteorological Office (Veðurstofa Íslands)",
            Self::Rmi => "Royal Meteorological Institute of Belgium (RMI / KMI)",
            Self::Ilmateenistus => "Estonian Environment Agency (Ilmateenistus)",
            Self::Anm => "Administrația Națională de Meteorologie (ANM)",
            Self::Dpc => "Protezione Civile — Radar-DPC",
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

pub fn resolve(lat: f64, lon: f64) -> ProviderId {
    geo::resolve(lat, lon)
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
        ProviderId::MeteoSwiss => vec![("MeteoSwiss Open Data", "https://www.meteoswiss.admin.ch")],
        ProviderId::MetEireann => vec![("Met Éireann Open Data", "https://www.met.ie")],
        ProviderId::Imgw => vec![("IMGW-PIB (open data)", "https://danepubliczne.imgw.pl")],
        ProviderId::Lhmt => vec![("LHMT / Meteo.lt (CC BY-SA 4.0)", "https://www.meteo.lt")],
        ProviderId::MeteoLux => vec![("MeteoLux / ANA (CC0)", "https://metapi.ana.lu")],
        ProviderId::Hko => vec![("Hong Kong Observatory (DATA.GOV.HK)", "https://data.gov.hk")],
        ProviderId::Nea => vec![("NEA / MSS (Open Data)", "https://data.gov.sg")],
        ProviderId::Chmi => vec![("ČHMÚ (CC BY 4.0)", "https://opendata.chmi.cz")],
        ProviderId::Dhmz => vec![("DHMZ (Open Licence Croatia)", "https://meteo.hr")],
        ProviderId::Arso => vec![("ARSO (CC BY 4.0)", "https://meteo.arso.gov.si")],
        ProviderId::Imo => vec![("Veðurstofa Íslands / IMO (CC BY 4.0)", "https://www.vedur.is")],
        ProviderId::Rmi => vec![("RMI / KMI Belgium (CC BY 4.0)", "https://opendata.meteo.be")],
        ProviderId::Ilmateenistus => vec![(
            "Estonian Environment Agency (CC BY 4.0)",
            "https://www.ilmateenistus.ee",
        )],
        ProviderId::Anm => vec![(
            "Administrația Națională de Meteorologie (CC BY 4.0)",
            "https://www.meteoromania.ro",
        )],
        ProviderId::Dpc => vec![(
            "Protezione Civile — Radar-DPC (CC BY-SA 4.0)",
            "https://radar.protezionecivile.it",
        )],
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
    /// The map section is actually on screen (frontends set this from the
    /// effective visibility; warning-only places have no map without polygons).
    pub map: bool,
    /// Days after the national horizon came from the opt-in Open-Meteo
    /// extension.
    pub horizon_extend: bool,
    /// The river-level tile is showing a river gauge (PEGELONLINE, IMGW,
    /// NOAA NWPS or the UK/French flood services).
    pub flood: bool,
    /// Attribution pair for the flood service that produced the shown river
    /// gauge (None when no gauge is shown).
    pub flood_source: Option<(&'static str, &'static str)>,
    /// The forecast came from Open-Meteo (MeteoSwiss hourly chart, all IMGW
    /// forecasts).
    pub hourly_open_meteo: bool,
    /// NOAA SWPC aurora data was loaded.
    pub aurora: bool,
    /// The opt-in ensemble confidence band came from Open-Meteo.
    pub confidence: bool,
    /// The 1991–2020 climate normals came from the Open-Meteo archive.
    pub climate: bool,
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
        ProviderId::Dmi => {
            out.push(("DMI (CC BY 4.0)", "https://opendataapi.dmi.dk"));
            if used.alerts {
                out.push(("MeteoAlarm (CC BY 4.0)", "https://meteoalarm.org"));
            }
        }
        ProviderId::MeteoSwiss => {
            out.push(("MeteoSwiss Open Data", "https://www.meteoswiss.admin.ch"));
            if used.alerts {
                out.push(("MeteoAlarm (CC BY 4.0)", "https://meteoalarm.org"));
            }
        }
        ProviderId::MetEireann => {
            out.push(("Met Éireann Open Data", "https://www.met.ie"));
        }
        ProviderId::Lhmt => {
            out.push(("LHMT / Meteo.lt (CC BY-SA 4.0)", "https://www.meteo.lt"));
            if used.alerts {
                out.push(("MeteoAlarm (CC BY 4.0)", "https://meteoalarm.org"));
            }
        }
        ProviderId::MeteoLux => {
            out.push(("MeteoLux / ANA (CC0)", "https://metapi.ana.lu"));
            if used.alerts {
                out.push(("MeteoAlarm (CC BY 4.0)", "https://meteoalarm.org"));
            }
        }
        ProviderId::Chmi => {
            out.push(("ČHMÚ (CC BY 4.0)", "https://opendata.chmi.cz"));
            if used.alerts {
                out.push(("MeteoAlarm (CC BY 4.0)", "https://meteoalarm.org"));
            }
        }
        ProviderId::Dhmz => {
            out.push(("DHMZ (Open Licence Croatia)", "https://meteo.hr"));
            if used.alerts {
                out.push(("MeteoAlarm (CC BY 4.0)", "https://meteoalarm.org"));
            }
        }
        ProviderId::Arso => {
            out.push(("ARSO (CC BY 4.0)", "https://meteo.arso.gov.si"));
            if used.alerts {
                out.push(("MeteoAlarm (CC BY 4.0)", "https://meteoalarm.org"));
            }
        }
        ProviderId::Imo => {
            out.push(("Veðurstofa Íslands / IMO (CC BY 4.0)", "https://www.vedur.is"));
        }
        ProviderId::Rmi => {
            out.push(("RMI / KMI Belgium (CC BY 4.0)", "https://opendata.meteo.be"));
            if used.alerts {
                out.push(("MeteoAlarm (CC BY 4.0)", "https://meteoalarm.org"));
            }
        }
        ProviderId::Ilmateenistus => {
            out.push((
                "Estonian Environment Agency (CC BY 4.0)",
                "https://www.ilmateenistus.ee",
            ));
            if used.alerts {
                out.push(("MeteoAlarm (CC BY 4.0)", "https://meteoalarm.org"));
            }
        }
        ProviderId::Anm => {
            out.push((
                "Administrația Națională de Meteorologie (CC BY 4.0)",
                "https://www.meteoromania.ro",
            ));
            if used.alerts {
                out.push(("MeteoAlarm (CC BY 4.0)", "https://meteoalarm.org"));
            }
        }
        ProviderId::Dpc => {
            out.push((
                "Protezione Civile — Radar-DPC (CC BY-SA 4.0)",
                "https://radar.protezionecivile.it",
            ));
            if used.alerts {
                out.push(("MeteoAlarm (CC BY 4.0)", "https://meteoalarm.org"));
            }
        }
        ProviderId::OpenMeteo => {
            out.push(open_meteo_attribution(used.air));
            if used.alerts {
                out.push(("MeteoAlarm (CC BY 4.0)", "https://meteoalarm.org"));
            }
        }
        other => out.extend(attribution(other)),
    }
    if id != ProviderId::OpenMeteo
        && (used.air
            || used.pressure
            || used.fallback
            || used.horizon_extend
            || used.hourly_open_meteo
            || used.confidence
            || used.climate)
    {
        out.push(open_meteo_attribution(used.air));
    }
    if used.aurora {
        out.push(("NOAA SWPC (public domain)", "https://www.swpc.noaa.gov"));
    }
    if used.flood {
        if let Some((name, url)) = used.flood_source {
            out.push((name, url));
        } else if id == ProviderId::Dwd {
            // Fallback for callers that only set the flood flag.
            out.push(("PEGELONLINE (WSV, DL-DE-Zero-2.0)", "https://www.pegelonline.wsv.de"));
        }
    }
    // Open-Meteo places only get a map when MeteoAlarm carried polygons; the
    // other providers' maps exist whenever their capabilities say so.
    let map_used = match id {
        ProviderId::OpenMeteo => used.map,
        _ => caps.has_map(),
    };
    if map_used {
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

/// Station pressure at `elevation` m reduced to mean sea level using the
/// barometric formula with the observed (or standard) temperature.
pub(crate) fn sea_level_pressure(pressure: f64, elevation: f64, temp_c: Option<f64>) -> f64 {
    let t_k = temp_c.unwrap_or(15.0) + 273.15;
    (pressure * (9.80665 * elevation / (287.05 * t_k)).exp()).clamp(850.0, 1100.0)
}

/// Magnus dew point (°C) from temperature and relative humidity in percent.
/// `None` unless humidity is above zero and the result is finite.
pub(crate) fn dew_point_c(temp: Option<f64>, humidity: Option<f64>) -> Option<f64> {
    let (t, r) = (temp?, humidity?);
    if !(r > 0.0) {
        return None;
    }
    let a = (r / 100.0).ln() + 17.27 * t / (237.7 + t);
    let d = 237.7 * a / (17.27 - a);
    d.is_finite().then_some(d)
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

pub(crate) fn is_eu_dst(utc: DateTime<Utc>) -> bool {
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
        ProviderId::GeoSphere | ProviderId::Smhi | ProviderId::MetNo | ProviderId::MeteoSwiss
        | ProviderId::Imgw | ProviderId::MeteoLux | ProviderId::Chmi | ProviderId::Dhmz
        | ProviderId::Arso | ProviderId::Rmi | ProviderId::Dpc => {
            zone_minutes(60, is_eu_dst(utc))
        }
        ProviderId::Lhmt | ProviderId::Ilmateenistus | ProviderId::Anm => {
            zone_minutes(120, is_eu_dst(utc))
        }
        ProviderId::Hko | ProviderId::Nea => zone_minutes(480, false),
        ProviderId::Imo => zone_minutes(0, false),
        ProviderId::MetEireann => zone_minutes(0, is_eu_dst(utc)),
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

/// Map an icon name (e.g. `rain`, `partly-cloudy-night`) back to its
/// canonical condition key for provider daily rows.
pub(crate) fn condition_from_icon(icon: Option<&str>) -> Option<String> {
    let icon = icon?;
    let condition = if icon.contains("thunder") {
        "thunderstorm"
    } else if icon.contains("rain") {
        "rain"
    } else if icon.contains("snow") {
        "snow"
    } else if icon.contains("sleet") {
        "sleet"
    } else if icon.contains("hail") {
        "hail"
    } else if icon == "fog" {
        "fog"
    } else {
        "dry"
    };
    Some(condition.to_string())
}

/// Prepend today's row from the hourly records when a provider's daily
/// forecast starts tomorrow (e.g. after the afternoon issuance update).
pub(crate) fn ensure_today_daily(
    mut daily: Vec<crate::api::DailyForecast>,
    records: &[crate::api::WeatherRecord],
    lat: f64,
    lon: f64,
    now: DateTime<Utc>,
) -> Vec<crate::api::DailyForecast> {
    let today = local_date(lat, lon, now);
    let today_str = today.to_string();
    if daily.iter().any(|d| d.date == today_str) {
        return daily;
    }
    if let Some(day) = crate::daily::aggregate(records)
        .into_iter()
        .find(|d| d.date == today)
    {
        let icon = day.icon.clone();
        daily.insert(
            0,
            crate::api::DailyForecast {
                date: today_str,
                tmin: day.tmin,
                tmax: day.tmax,
                precipitation: day.precip_known.then_some(day.precip_sum),
                precipitation_q10: None,
                precipitation_q90: None,
                sunshine_min: day.sunshine_min,
                condition: condition_from_icon(icon.as_deref()),
                icon,
            },
        );
    }
    daily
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
    ttl: StdDuration,
    bytes: Vec<u8>,
}

static BODY_CACHE: OnceLock<Mutex<HashMap<String, CachedBody>>> = OnceLock::new();
const MAX_BODY_CACHE_ENTRIES: usize = 160;
const MAX_BODY_CACHE_BYTES: usize = 32 * 1024 * 1024;

/// Evict by each entry's own TTL, then the oldest entries until the entry and
/// byte budgets fit the incoming body.
fn prune_body_cache(map: &mut HashMap<String, CachedBody>, incoming_bytes: usize) {
    if incoming_bytes > MAX_BODY_CACHE_BYTES {
        return;
    }
    if map.len() >= MAX_BODY_CACHE_ENTRIES {
        map.retain(|_, entry| entry.at.elapsed() < entry.ttl);
    }
    let mut total: usize = map.values().map(|entry| entry.bytes.len()).sum();
    while !map.is_empty()
        && (map.len() >= MAX_BODY_CACHE_ENTRIES || total + incoming_bytes > MAX_BODY_CACHE_BYTES)
    {
        if let Some(oldest) = map.iter().min_by_key(|(_, e)| e.at).map(|(k, _)| k.clone()) {
            if let Some(removed) = map.remove(&oldest) {
                total = total.saturating_sub(removed.bytes.len());
            }
        } else {
            break;
        }
    }
}

pub(crate) fn cached_get_bytes(
    url: &str,
    params: &[(&str, String)],
    limit: u64,
    ttl: StdDuration,
) -> ApiResult<Vec<u8>> {
    let key = format!("{url}?{params:?}");
    let cell = BODY_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(entry) = cell.lock().unwrap().get(&key) {
        if entry.at.elapsed() < entry.ttl {
            return Ok(entry.bytes.clone());
        }
    }
    let bytes = crate::api::get_bytes_url(url, params, limit)?;
    {
        let mut map = cell.lock().unwrap();
        prune_body_cache(&mut map, bytes.len());
        if bytes.len() <= MAX_BODY_CACHE_BYTES {
            map.insert(key, CachedBody { at: Instant::now(), ttl, bytes: bytes.clone() });
        }
    }
    Ok(bytes)
}

/// Mark a response as delivered by the Open-Meteo fallback so the sources
/// footer credits it (the flag survives in the offline cache).
pub(crate) trait MarkFallback {
    fn mark_fallback(&mut self);
    /// A 200 answer with a changed shape parses (all fields default) to an
    /// empty value; that must trigger the fallback like an error does.
    fn is_empty_answer(&self) -> bool { false }
}

impl MarkFallback for CurrentResponse {
    fn mark_fallback(&mut self) { self.fallback = true; }
    fn is_empty_answer(&self) -> bool {
        let w = &self.weather;
        w.temperature.is_none()
            && w.dew_point.is_none()
            && w.relative_humidity.is_none()
            && w.pressure_msl.is_none()
            && w.visibility.is_none()
            && w.cloud_cover.is_none()
            && w.precipitation_60.is_none()
            && w.wind_speed_10.is_none()
            && w.wind_gust_speed_10.is_none()
    }
}

impl MarkFallback for WeatherResponse {
    fn mark_fallback(&mut self) { self.fallback = true; }
    fn is_empty_answer(&self) -> bool {
        self.weather.is_empty() && self.daily.is_empty()
    }
}

/// Keep serving weather when a national service is down: retry the request at
/// Open-Meteo. A failed fallback returns both errors, so offline handling and
/// cached data still work as before.
pub(crate) fn with_open_meteo_fallback<T: MarkFallback>(
    primary: ApiResult<T>,
    fallback: impl FnOnce() -> ApiResult<T>,
) -> ApiResult<T> {
    let primary = match primary {
        Ok(value) if !value.is_empty_answer() => Ok(value),
        Ok(_) => Err("empty provider answer".to_string()),
        Err(error) => Err(error),
    };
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

pub fn current_weather(lat: f64, lon: f64, _tz: &str) -> ApiResult<CurrentResponse> {
    let id = resolve(lat, lon);
    let primary = match id {
        ProviderId::Dwd => dwd::current_weather(lat, lon, DWD_TZ),
        ProviderId::GeoSphere => geosphere::current_weather(lat, lon),
        ProviderId::Smhi => smhi::current_weather(lat, lon),
        ProviderId::Nws => nws::current_weather(lat, lon),
        ProviderId::Eccc => eccc::current_weather(lat, lon),
        ProviderId::MetNo => metno::current_weather(lat, lon),
        ProviderId::Dmi => dmi::current_weather(lat, lon),
        ProviderId::Fmi => fmi::current_weather(lat, lon),
        ProviderId::MeteoSwiss => meteoswiss::current_weather(lat, lon),
        ProviderId::MetEireann => met_eireann::current_weather(lat, lon),
        ProviderId::Imgw => imgw::current_weather(lat, lon),
        ProviderId::Lhmt => lhmt::current_weather(lat, lon),
        ProviderId::MeteoLux => meteolux::current_weather(lat, lon),
        ProviderId::Hko => hko::current_weather(lat, lon),
        ProviderId::Nea => nea::current_weather(lat, lon),
        ProviderId::Chmi => chmi::current_weather(lat, lon),
        ProviderId::Dhmz => dhmz::current_weather(lat, lon),
        ProviderId::Arso => arso::current_weather(lat, lon),
        ProviderId::Imo => imo::current_weather(lat, lon),
        ProviderId::Rmi => rmi::current_weather(lat, lon),
        ProviderId::Ilmateenistus => ilmateenistus::current_weather(lat, lon),
        ProviderId::Anm => anm::current_weather(lat, lon),
        ProviderId::Dpc => dpc::current_weather(lat, lon),
        ProviderId::OpenMeteo => open_meteo::current_weather(lat, lon),
    };
    // DPC has no station network and already uses Open-Meteo for current conditions.
    if matches!(id, ProviderId::OpenMeteo | ProviderId::Dpc) {
        return primary;
    }
    with_open_meteo_fallback(primary, || open_meteo::current_weather(lat, lon))
}

pub fn weather(
    cache: &Cache,
    lat: f64,
    lon: f64,
    _date: &str,
    _last_date: &str,
    tz: &str,
    extend: bool,
    confidence: bool,
) -> ApiResult<WeatherResponse> {
    let id = resolve(lat, lon);
    let primary = match id {
        ProviderId::Dwd => {
            let (date, last_date) = dwd_day_window(Utc::now());
            dwd::weather(lat, lon, &date, &last_date, DWD_TZ)
        }
        ProviderId::GeoSphere => geosphere::weather(lat, lon),
        ProviderId::Smhi => smhi::weather(lat, lon),
        ProviderId::Nws => nws::weather(lat, lon),
        ProviderId::Eccc => eccc::weather(lat, lon),
        ProviderId::MetNo => metno::weather(lat, lon),
        ProviderId::Dmi => dmi::weather(lat, lon),
        ProviderId::Fmi => fmi::weather(lat, lon),
        ProviderId::MeteoSwiss => meteoswiss::weather(cache, lat, lon, tz),
        ProviderId::MetEireann => met_eireann::weather(lat, lon),
        ProviderId::Imgw => imgw::weather(lat, lon),
        ProviderId::Lhmt => lhmt::weather(lat, lon),
        ProviderId::MeteoLux => meteolux::weather(lat, lon),
        ProviderId::Hko => hko::weather(lat, lon),
        ProviderId::Nea => nea::weather(lat, lon),
        ProviderId::Chmi => chmi::weather(lat, lon),
        ProviderId::Dhmz => dhmz::weather(lat, lon),
        ProviderId::Arso => arso::weather(lat, lon),
        ProviderId::Imo => imo::weather(lat, lon),
        ProviderId::Rmi => rmi::weather(lat, lon),
        ProviderId::Ilmateenistus => ilmateenistus::weather(lat, lon),
        ProviderId::Anm => anm::weather(lat, lon),
        ProviderId::Dpc => dpc::weather(lat, lon),
        ProviderId::OpenMeteo => open_meteo::weather(lat, lon),
    };
    // These providers use Open-Meteo for the hourly forecast by design; no second fallback.
    let result = if matches!(
        id,
        ProviderId::OpenMeteo
            | ProviderId::Imgw
            | ProviderId::Chmi
            | ProviderId::Imo
            | ProviderId::Rmi
            | ProviderId::Ilmateenistus
            | ProviderId::Anm
            | ProviderId::Dpc
    ) {
        primary
    } else {
        let primary = with_open_meteo_fallback(primary, || open_meteo::weather(lat, lon));
        if !extend || !matches!(id, ProviderId::GeoSphere | ProviderId::Dmi) {
            if id == ProviderId::Arso && extend {
                match primary {
                    Ok(response) if !response.fallback => {
                        Ok(arso::extend_horizon(response, lat, lon))
                    }
                    other => other,
                }
            } else {
                primary
            }
        } else {
            match primary {
                // A fallback answer already covers ten days.
                Ok(response) if response.fallback => Ok(response),
                Ok(response) => Ok(merge_horizon_extension(response, open_meteo::weather(lat, lon))),
                Err(error) => Err(error),
            }
        }
    };
    match result {
        Ok(mut response) if confidence => {
            // The opt-in ensemble band is optional: a failed band request keeps
            // the normal forecast without a band instead of failing the weather.
            if let Ok(points) = crate::confidence::fetch(lat, lon) {
                if !points.is_empty() {
                    response.confidence = points;
                    response.confidence_open_meteo = true;
                }
            }
            Ok(response)
        }
        other => other,
    }
}

/// Append Open-Meteo's days after the national horizon. The last national day
/// stays national (it may be partial); extension records for that date or
/// earlier are dropped so no day is duplicated. A failed extension fetch
/// returns the national forecast unchanged.
fn merge_horizon_extension(
    mut primary: WeatherResponse,
    extension: ApiResult<WeatherResponse>,
) -> WeatherResponse {
    let Some(last_national) = primary
        .weather
        .iter()
        .filter_map(|record| crate::api::parse_ts(&record.timestamp))
        .map(|ts| ts.date_naive())
        .max()
    else {
        return primary;
    };
    let Ok(extension) = extension else { return primary };
    let mut added = false;
    for record in extension.weather {
        let Some(date) = crate::api::parse_ts(&record.timestamp).map(|ts| ts.date_naive()) else {
            continue;
        };
        if date > last_national {
            primary.weather.push(record);
            added = true;
        }
    }
    if added {
        primary.weather.sort_by_cached_key(|record| {
            crate::api::parse_ts(&record.timestamp)
                .map(|ts| (false, ts.timestamp()))
                .unwrap_or((true, 0))
        });
        primary.days4_10_open_meteo = true;
    }
    primary
}

pub fn history_day(
    cache: &Cache,
    lat: f64,
    lon: f64,
    date: &str,
    last_date: &str,
    _tz: &str,
) -> ApiResult<Option<WeatherResponse>> {
    let day = date.get(..10).unwrap_or(date);
    let id = resolve(lat, lon);
    let primary = match id {
        ProviderId::Dwd => dwd::history_day(lat, lon, date, last_date, DWD_TZ),
        ProviderId::GeoSphere => geosphere::history_day(lat, lon, day),
        ProviderId::Smhi | ProviderId::MetNo => Ok(None),
        ProviderId::Nws => nws::history_day(lat, lon, day),
        ProviderId::Eccc => eccc::history_day(lat, lon, day),
        ProviderId::Dmi => dmi::history_day(lat, lon, day),
        ProviderId::Fmi => fmi::history_day(lat, lon, day),
        ProviderId::MeteoSwiss => meteoswiss::history_day(cache, lat, lon, day),
        ProviderId::MetEireann | ProviderId::Imgw | ProviderId::MeteoLux | ProviderId::Dhmz
        | ProviderId::Arso | ProviderId::Ilmateenistus | ProviderId::Anm => Ok(None),
        ProviderId::Lhmt => lhmt::history_day(lat, lon, day),
        ProviderId::Hko => hko::history_day(lat, lon, day),
        ProviderId::Nea => nea::history_day(lat, lon, day),
        ProviderId::Chmi => chmi::history_day(lat, lon, day),
        ProviderId::Imo => imo::history_day(lat, lon, day),
        ProviderId::Rmi => rmi::history_day(lat, lon, day),
        ProviderId::Dpc => dpc::history_day(lat, lon, day),
        ProviderId::OpenMeteo => open_meteo::history_day(lat, lon, day),
    };
    // These providers already use Open-Meteo for history by design; no second fallback.
    if matches!(
        id,
        ProviderId::OpenMeteo | ProviderId::Nws | ProviderId::Hko | ProviderId::Nea | ProviderId::Dpc
    ) {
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

pub fn alerts(lat: f64, lon: f64, _tz: &str) -> ApiResult<AlertsResponse> {
    match resolve(lat, lon) {
        ProviderId::Dwd => dwd::alerts(lat, lon, DWD_TZ),
        ProviderId::GeoSphere => geosphere::alerts(lat, lon),
        ProviderId::Smhi => smhi::alerts(lat, lon),
        ProviderId::Nws => nws::alerts(lat, lon),
        ProviderId::Eccc => eccc::alerts(lat, lon),
        ProviderId::MetNo => metno::alerts(lat, lon),
        ProviderId::Dmi | ProviderId::OpenMeteo | ProviderId::MeteoSwiss | ProviderId::Lhmt
        | ProviderId::Chmi | ProviderId::Dhmz | ProviderId::Arso | ProviderId::Rmi
        | ProviderId::Anm | ProviderId::Dpc => {
            meteoalarm::alerts(lat, lon)
        }
        ProviderId::MetEireann => met_eireann::alerts(lat, lon),
        ProviderId::Imgw => imgw::alerts(lat, lon),
        ProviderId::Fmi => fmi::alerts(lat, lon),
        ProviderId::MeteoLux => meteolux::alerts(lat, lon),
        ProviderId::Ilmateenistus => ilmateenistus::alerts(lat, lon),
        ProviderId::Hko => hko::alerts(lat, lon),
        ProviderId::Imo => imo::alerts(lat, lon),
        ProviderId::Nea => Ok(AlertsResponse { alerts: Vec::new(), location: None, civil_failed: false }),
    }
}

/// True when moving between the two points crosses a provider, country or
/// MeteoAlarm warning-region border, even when the move is shorter than the
/// general GPS drift threshold.
pub fn warning_region_changed(from_lat: f64, from_lon: f64, to_lat: f64, to_lon: f64) -> bool {
    let from_provider = resolve(from_lat, from_lon);
    if from_provider != resolve(to_lat, to_lon) {
        return true;
    }
    let from_iso = geo::country_code(from_lat, from_lon);
    let to_iso = geo::country_code(to_lat, to_lon);
    if from_iso != to_iso {
        return true;
    }
    if matches!(
        from_provider,
        ProviderId::Dmi | ProviderId::OpenMeteo | ProviderId::MeteoSwiss
            | ProviderId::Lhmt | ProviderId::MeteoLux | ProviderId::Chmi
            | ProviderId::Dhmz | ProviderId::Arso | ProviderId::Rmi
            | ProviderId::Ilmateenistus | ProviderId::Anm | ProviderId::Dpc
    ) {
        let Some(iso) = to_iso else { return false; };
        return emma::codes_for_point(iso, from_lat, from_lon)
            != emma::codes_for_point(iso, to_lat, to_lon);
    }
    false
}

/// Fetch alerts and persist them in the provider's offline cache. MeteoAlarm
/// keeps the raw feed per country so the next start can re-filter it at the
/// exact current point; other providers keep their legacy `alerts` entry.
pub fn alerts_cached(cache: &Cache, lat: f64, lon: f64, tz: &str) -> ApiResult<AlertsResponse> {
    match resolve(lat, lon) {
        ProviderId::Dmi | ProviderId::OpenMeteo | ProviderId::MeteoSwiss | ProviderId::Lhmt
        | ProviderId::Chmi | ProviderId::Dhmz | ProviderId::Arso | ProviderId::Rmi
        | ProviderId::Anm | ProviderId::Dpc => {
            meteoalarm::alerts_cached(cache, lat, lon)
        }
        _ => {
            let resp = alerts(lat, lon, tz)?;
            cache.save("alerts", lat, lon, &resp);
            Ok(resp)
        }
    }
}

/// Load alerts from the offline cache for `(lat, lon)`. MeteoAlarm feeds are
/// re-filtered at the requested point so small GPS changes keep their warnings.
pub fn cached_alerts(
    cache: &Cache, lat: f64, lon: f64, max_age_secs: i64,
) -> Option<(AlertsResponse, std::time::SystemTime)> {
    match resolve(lat, lon) {
        ProviderId::Dmi | ProviderId::OpenMeteo | ProviderId::MeteoSwiss | ProviderId::Lhmt
        | ProviderId::Chmi | ProviderId::Dhmz | ProviderId::Arso | ProviderId::Rmi
        | ProviderId::Anm | ProviderId::Dpc => {
            meteoalarm::cached_alerts(cache, lat, lon, max_age_secs)
        }
        _ => cache.load("alerts", lat, lon, max_age_secs),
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
        ProviderId::Dmi | ProviderId::OpenMeteo | ProviderId::MeteoSwiss
        | ProviderId::Lhmt | ProviderId::MeteoLux | ProviderId::Chmi
        | ProviderId::Dhmz | ProviderId::Arso | ProviderId::Rmi
        | ProviderId::Ilmateenistus | ProviderId::Anm | ProviderId::Dpc => {
            meteoalarm::warning_map(lat, lon, now)
        }
        ProviderId::MetEireann => met_eireann::warning_map(lat, lon),
        ProviderId::Imo => imo::warning_map(lat, lon, now),
        ProviderId::Imgw | ProviderId::Hko | ProviderId::Nea => Ok(WarningMap::default()),
    }
}

pub fn supports_official_uv(lat: f64, lon: f64) -> bool {
    matches!(
        resolve(lat, lon),
        ProviderId::Dwd
            | ProviderId::Eccc
            | ProviderId::MeteoLux
            | ProviderId::Hko
            | ProviderId::Nea
            | ProviderId::Dhmz
            | ProviderId::Ilmateenistus
    )
}

pub fn official_uv(lat: f64, lon: f64) -> ApiResult<Option<OfficialUvReport>> {
    match resolve(lat, lon) {
        ProviderId::Dwd => dwd::official_uv(lat, lon),
        ProviderId::Eccc => eccc::official_uv(lat, lon),
        ProviderId::MeteoLux => meteolux::official_uv(lat, lon),
        ProviderId::Hko => hko::official_uv(lat, lon),
        ProviderId::Nea => nea::official_uv(lat, lon),
        ProviderId::Dhmz => dhmz::official_uv(lat, lon),
        ProviderId::Ilmateenistus => ilmateenistus::official_uv(lat, lon),
        _ => Ok(None),
    }
}

pub fn pollen(lat: f64, lon: f64) -> ApiResult<Option<PollenReport>> {
    match resolve(lat, lon) {
        ProviderId::Dwd => dwd::pollen(lat, lon),
        ProviderId::MeteoSwiss => meteoswiss::pollen(lat, lon),
        _ => Ok(None),
    }
}

pub fn biowetter(lat: f64, lon: f64) -> ApiResult<Option<BiowetterReport>> {
    match resolve(lat, lon) {
        ProviderId::Dwd => dwd::biowetter(lat, lon),
        ProviderId::Dhmz => dhmz::biowetter(lat, lon),
        _ => Ok(None),
    }
}

pub fn fire_danger(cache: &Cache, lat: f64, lon: f64) -> ApiResult<Option<FireDangerReport>> {
    match resolve(lat, lon) {
        ProviderId::Dwd => dwd::fire_danger(cache, lat, lon),
        ProviderId::Smhi => smhi::fire_danger(lat, lon),
        ProviderId::Dhmz => dhmz::fire_danger(cache, lat, lon),
        _ => Ok(None),
    }
}

pub fn report(lat: f64, lon: f64, state: Option<&str>) -> ApiResult<Option<DwdReport>> {
    match resolve(lat, lon) {
        ProviderId::Dwd => dwd::report(lat, lon, state),
        ProviderId::Nws => nws::report(lat, lon),
        ProviderId::Eccc => eccc::report(lat, lon),
        ProviderId::MetEireann => met_eireann::report(lat, lon),
        ProviderId::MeteoLux => meteolux::report(lat, lon),
        ProviderId::Hko => hko::report(lat, lon),
        ProviderId::Chmi => chmi::report(lat, lon),
        ProviderId::Arso => arso::report(lat, lon),
        ProviderId::Ilmateenistus => ilmateenistus::report(lat, lon),
        _ => Ok(None),
    }
}

/// Contextual river-level tile: PEGELONLINE in Germany, IMGW hydro gauges in
/// Poland. Both report only elevated water levels.
pub fn flood(lat: f64, lon: f64) -> ApiResult<Option<crate::flood::FloodReport>> {
    match resolve(lat, lon) {
        ProviderId::Dwd | ProviderId::Nws | ProviderId::OpenMeteo => {
            crate::flood::report(lat, lon)
        }
        ProviderId::Imgw => imgw::hydro_report(lat, lon),
        _ => Ok(None),
    }
}

pub fn rain_nowcast(
    lat: f64,
    lon: f64,
    _tz: &str,
    now: DateTime<Utc>,
    coverage: &str,
) -> ApiResult<Option<Nowcast>> {
    match resolve(lat, lon) {
        ProviderId::Dwd => {
            let date = (now - Duration::minutes(15)).to_rfc3339();
            let last = (now + Duration::hours(2)).to_rfc3339();
            dwd::rain_nowcast(lat, lon, 20_000, &date, &last, DWD_TZ, now)
        }
        ProviderId::GeoSphere => geosphere::rain_nowcast(lat, lon, now),
        ProviderId::MetNo => metno::rain_nowcast(lat, lon, now),
        ProviderId::Eccc => eccc::rain_nowcast(lat, lon, coverage, now),
        ProviderId::Nea => nea::rain_nowcast(lat, lon, now),
        ProviderId::Chmi => chmi::rain_nowcast(lat, lon, now),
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
        ProviderId::Chmi => chmi::radar_frames(lat, lon),
        ProviderId::Arso => arso::radar_frames(lat, lon),
        ProviderId::Dpc => dpc::radar_frames(lat, lon),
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
        assert!(!nws.iter().any(|n| n.contains("sunrise-sunset")), "{nws:?}");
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

        // Austria has no radar but warning polygons, so it gets the map and
        // its OpenFreeMap/OpenMapTiles/OpenStreetMap credits.
        let at = names(active_attribution(Some(ProviderId::GeoSphere), UsedSources::default()));
        assert_eq!(
            at,
            vec![
                "GeoSphere Austria (CC BY 4.0)",
                "OpenFreeMap",
                "© OpenMapTiles",
                "Data from OpenStreetMap",
            ]
        );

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
        let answer = || WeatherResponse { weather: Vec::new(), fallback: false, days4_10_open_meteo: false, daily: Vec::new(), hourly_open_meteo: false, confidence: Vec::new(), confidence_open_meteo: false, };
        let real = || {
            let mut a = answer();
            a.weather.push(crate::api::WeatherRecord {
                timestamp: "2026-12-13T06:00:00+00:00".into(),
                temperature: Some(1.0), precipitation: None, precipitation_probability: None,
                relative_humidity: None, condition: None, icon: None, solar: None, sunshine: None,
                wind_speed: None, wind_direction: None, wind_gust_speed: None,
            });
            a
        };

        let primary = with_open_meteo_fallback::<WeatherResponse>(Ok(real()), || panic!("primary answer must not fall back"))
            .expect("primary answer");
        assert!(!primary.fallback);

        let mut calls = 0;
        let fallback = with_open_meteo_fallback::<WeatherResponse>(Err("HTTP 502".into()), || {
            calls += 1;
            Ok(real())
        })
        .expect("fallback answer");
        assert!(fallback.fallback);
        assert_eq!(calls, 1);

        // A 200 with a changed shape parses to an empty answer: fall back too.
        let mut calls = 0;
        let empty = with_open_meteo_fallback::<WeatherResponse>(Ok(answer()), || {
            calls += 1;
            Ok(real())
        })
        .expect("fallback answer for empty primary");
        assert!(empty.fallback);
        assert_eq!(calls, 1);

        let empty_current = CurrentResponse {
            weather: serde_json::from_str(r#"{"timestamp":""}"#).unwrap(),
            sources: Vec::new(),
            fallback: false,
        };
        assert!(empty_current.is_empty_answer());

        // Both providers down: keep both errors for the offline handling.
        let error = with_open_meteo_fallback::<WeatherResponse>(Err("HTTP 502".into()), || Err("offline".into()))
            .expect_err("both failed");
        assert!(error.contains("502") && error.contains("offline"), "{error}");
    }

    #[test]
    fn dew_point_uses_the_magnus_formula_and_rejects_bad_input() {
        let d = dew_point_c(Some(20.0), Some(50.0)).expect("dew point");
        assert!((d - 9.26).abs() < 0.05, "{d}");
        assert_eq!(dew_point_c(Some(20.0), Some(0.0)), None);
        assert_eq!(dew_point_c(None, Some(50.0)), None);
        assert_eq!(dew_point_c(Some(f64::NAN), Some(50.0)), None);
    }

    #[test]
    fn map_ordered_keeps_order_with_limited_workers() {
        let items: Vec<usize> = (0..20).collect();
        let out = map_ordered(&items, 4, |i| i * 2);
        assert_eq!(out, items.iter().map(|i| i * 2).collect::<Vec<_>>());
    }

    #[test]
    fn provider_urls_and_ids_are_restricted() {
        assert!(trusted_provider_url(BASE_NWS, "https://api.weather.gov/gridpoints/OKX/1,2"));
        assert!(!trusted_provider_url(BASE_NWS, "https://evil.example/gridpoints"));
        assert!(!trusted_provider_url(BASE_NWS, "http://api.weather.gov/gridpoints"));
        assert!(!trusted_provider_url(BASE_NWS, "https://api.weather.gov/../secret"));
        assert!(!trusted_provider_url(BASE_NWS, "https://api.weather.gov/\\evil"));
        assert!(valid_path_id("OKX"));
        assert!(valid_path_id("12345"));
        assert!(!valid_path_id(""));
        assert!(!valid_path_id(".."));
        assert!(!valid_path_id("OKX/../x"));
    }

    #[test]
    fn dwd_window_uses_berlin_midnight_year_round() {
        let summer = crate::api::parse_ts("2026-07-15T10:00:00Z").unwrap().with_timezone(&Utc);
        let (start, end) = dwd_day_window(summer);
        assert_eq!(start, "2026-07-15T00:00:00+02:00");
        assert_eq!(end, "2026-07-25T00:00:00+02:00");
        let winter = crate::api::parse_ts("2026-01-15T10:00:00Z").unwrap().with_timezone(&Utc);
        let (start, _) = dwd_day_window(winter);
        assert_eq!(start, "2026-01-15T00:00:00+01:00");
        // Autumn changeover day: local midnight is still CEST (+02:00) even
        // after the clocks went back earlier that morning.
        let changeover = crate::api::parse_ts("2026-10-25T10:00:00Z").unwrap().with_timezone(&Utc);
        let (start, _) = dwd_day_window(changeover);
        assert_eq!(start, "2026-10-25T00:00:00+02:00");
    }

    const BASE_NWS: &str = "https://api.weather.gov";

    #[test]
    fn body_cache_prunes_by_own_ttl_and_evicts_one_oldest() {
        let now = Instant::now();
        let entry = |secs_ago: u64, ttl_secs: u64| CachedBody {
            at: now - StdDuration::from_secs(secs_ago),
            ttl: StdDuration::from_secs(ttl_secs),
            bytes: Vec::new(),
        };
        let mut map: HashMap<String, CachedBody> = HashMap::new();
        // One short-TTL entry already expired, one long-TTL entry of the same age that is still fresh.
        map.insert("expired-short".into(), entry(120, 60));
        map.insert("still-fresh".into(), entry(120, 300));
        for i in 0..(MAX_BODY_CACHE_ENTRIES - 2) {
            map.insert(format!("radar-{i}"), entry(10 + i as u64, 600));
        }
        prune_body_cache(&mut map, 0);
        assert!(!map.contains_key("expired-short"));
        assert!(map.contains_key("still-fresh"));
        assert_eq!(map.len(), MAX_BODY_CACHE_ENTRIES - 1);

        // Full of fresh entries: the oldest entry is evicted to make room.
        let mut map: HashMap<String, CachedBody> = HashMap::new();
        for i in 0..MAX_BODY_CACHE_ENTRIES {
            map.insert(format!("radar-{i}"), entry(10 + i as u64, 600));
        }
        prune_body_cache(&mut map, 0);
        assert_eq!(map.len(), MAX_BODY_CACHE_ENTRIES - 1);
        assert!(!map.contains_key(&format!("radar-{}", MAX_BODY_CACHE_ENTRIES - 1)));
        assert!(map.contains_key("radar-0"));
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
        // DWD-only satellite layer and German PEGELONLINE gauges are not offered in Sweden.
        let se = capabilities(ProviderId::Smhi);
        assert!(se.radar && se.fire_danger);
        assert!(!se.map_layers && !se.flood);
    }

    fn record(ts: &str, temperature: f64) -> crate::api::WeatherRecord {
        crate::api::WeatherRecord {
            timestamp: ts.into(), temperature: Some(temperature), precipitation: None,
            precipitation_probability: None, relative_humidity: None, condition: None,
            icon: None, solar: None, sunshine: None, wind_speed: None, wind_direction: None,
            wind_gust_speed: None,
        }
    }

    #[test]
    fn horizon_extension_keeps_national_days_and_appends_open_meteo() {
        let primary = WeatherResponse {
            weather: vec![
                record("2026-12-14T12:00:00+01:00", 1.0),
                record("2026-12-16T12:00:00+01:00", 3.0),
            ],
            fallback: false,
            days4_10_open_meteo: false, daily: Vec::new(), hourly_open_meteo: false, confidence: Vec::new(), confidence_open_meteo: false,
        };
        let extension = WeatherResponse {
            weather: vec![
                record("2026-12-15T00:00:00+01:00", 9.0),
                record("2026-12-16T18:00:00+01:00", 8.0),
                record("2026-12-17T00:00:00+01:00", 7.0),
                record("2026-12-18T00:00:00+01:00", 6.0),
            ],
            fallback: false,
            days4_10_open_meteo: false, daily: Vec::new(), hourly_open_meteo: false, confidence: Vec::new(), confidence_open_meteo: false,
        };
        let merged = merge_horizon_extension(primary, Ok(extension));
        assert!(merged.days4_10_open_meteo);
        let dates: Vec<&str> = merged.weather.iter().map(|r| &r.timestamp[..10]).collect();
        // Open-Meteo records up to the last national day are dropped: no day
        // is duplicated, the national tail day stays national.
        assert_eq!(dates, vec!["2026-12-14", "2026-12-16", "2026-12-17", "2026-12-18"]);

        // A failed extension fetch leaves the national forecast untouched.
        let national = WeatherResponse {
            weather: vec![record("2026-12-14T12:00:00+01:00", 1.0)],
            fallback: false,
            days4_10_open_meteo: false, daily: Vec::new(), hourly_open_meteo: false, confidence: Vec::new(), confidence_open_meteo: false,
        };
        let untouched = merge_horizon_extension(national, Err("offline".into()));
        assert!(!untouched.days4_10_open_meteo);
        assert_eq!(untouched.weather.len(), 1);
    }

    #[test]
    fn dwd_serves_the_optional_map_and_flood_layers() {
        let dwd = capabilities_for(52.52, 13.405);
        assert!(dwd.map_layers && dwd.flood);
        let austria = capabilities_for(48.2, 16.37);
        assert!(!austria.map_layers && !austria.flood);
    }

    #[test]
    fn only_short_horizon_providers_offer_the_extension() {
        assert!(capabilities(ProviderId::GeoSphere).horizon_extend);
        assert!(capabilities(ProviderId::Dmi).horizon_extend);
        assert!(capabilities(ProviderId::Arso).horizon_extend);
        assert!(!capabilities(ProviderId::Dwd).horizon_extend);
        assert!(!capabilities(ProviderId::Smhi).horizon_extend);
        assert!(!capabilities(ProviderId::OpenMeteo).horizon_extend);
    }

    #[test]
    fn horizon_extension_credits_open_meteo() {
        let names = |list: Vec<(&'static str, &'static str)>| {
            list.into_iter().map(|(name, _)| name).collect::<Vec<_>>()
        };
        let extended = names(active_attribution(
            Some(ProviderId::GeoSphere),
            UsedSources { horizon_extend: true, ..UsedSources::default() },
        ));
        assert!(extended.iter().any(|n| n.contains("Open-Meteo")), "{extended:?}");
        let plain = names(active_attribution(Some(ProviderId::GeoSphere), UsedSources::default()));
        assert!(!plain.iter().any(|n| n.contains("Open-Meteo")), "{plain:?}");
    }

    #[test]
    fn cross_provider_extras_are_credited_only_when_used() {
        let names = |list: Vec<(&'static str, &'static str)>| {
            list.into_iter().map(|(name, _)| name).collect::<Vec<_>>()
        };
        let plain = names(active_attribution(
            Some(ProviderId::Dwd),
            UsedSources::default(),
        ));
        assert!(!plain.iter().any(|n| n.contains("NOAA SWPC")), "{plain:?}");
        let extra = names(active_attribution(
            Some(ProviderId::Dwd),
            UsedSources { aurora: true, confidence: true, climate: true, ..UsedSources::default() },
        ));
        assert!(extra.iter().any(|n| n.contains("NOAA SWPC")), "{extra:?}");
        assert_eq!(extra.iter().filter(|n| n.contains("Open-Meteo")).count(), 1, "{extra:?}");
        let open = names(active_attribution(
            Some(ProviderId::OpenMeteo),
            UsedSources { aurora: true, ..UsedSources::default() },
        ));
        assert!(open.iter().any(|n| n.contains("NOAA SWPC")), "{open:?}");
        assert_eq!(
            open.iter().filter(|n| n.contains("Open-Meteo")).count(),
            1,
            "Open-Meteo must not be credited twice: {open:?}",
        );
    }

    #[test]
    fn warning_region_changes_follow_borders_but_ignore_drift() {
        assert!(!warning_region_changed(41.90280, 12.49640, 41.90286, 12.49640));
        assert!(warning_region_changed(42.612, 11.734, 42.614, 11.726));
        assert!(warning_region_changed(47.663, 9.175, 47.646, 9.178));
    }

    #[test]
    fn ireland_and_poland_capabilities_and_attribution() {
        let ie = capabilities_for(53.349, -6.260);
        assert!(ie.station && ie.warnings && ie.warning_map && ie.report);
        assert!(!ie.radar && !ie.rain_nowcast && !ie.pollen && !ie.flood && !ie.history);
        let pl = capabilities_for(52.230, 21.011);
        assert!(pl.station && pl.warnings && pl.flood);
        assert!(!pl.warning_map && !pl.report && !pl.history && !pl.radar);
        // Northern Ireland is not Met Éireann: Open-Meteo fallback + UK feed.
        assert_eq!(resolve(54.997, -7.309), ProviderId::OpenMeteo);
        assert_eq!(geo::country_code(54.997, -7.309), Some("GB"));
        assert_eq!(meteoalarm::feed_slug("GB"), Some("united-kingdom"));
        assert_eq!(geo::country_code(53.349, -6.260), Some("IE"));
        assert_eq!(geo::country_code(52.230, 21.011), Some("PL"));
        let names = |list: Vec<(&'static str, &'static str)>| {
            list.into_iter().map(|(name, _)| name).collect::<Vec<_>>()
        };
        let ie_credit = names(active_attribution(
            Some(ProviderId::MetEireann),
            UsedSources { alerts: true, ..UsedSources::default() },
        ));
        assert!(ie_credit.iter().any(|n| n.contains("Met Éireann")), "{ie_credit:?}");
        assert!(!ie_credit.iter().any(|n| n.contains("MeteoAlarm")), "{ie_credit:?}");
        let ie_plain = names(active_attribution(Some(ProviderId::MetEireann), UsedSources::default()));
        assert!(!ie_plain.iter().any(|n| n.contains("MeteoAlarm")), "{ie_plain:?}");
        let pl_credit = names(active_attribution(
            Some(ProviderId::Imgw),
            UsedSources { hourly_open_meteo: true, confidence: true, flood: true, ..UsedSources::default() },
        ));
        assert!(pl_credit.iter().any(|n| n.contains("IMGW-PIB")), "{pl_credit:?}");
        assert!(pl_credit.iter().any(|n| n.contains("Open-Meteo")), "{pl_credit:?}");
        assert!(!pl_credit.iter().any(|n| n.contains("PEGELONLINE")), "{pl_credit:?}");
        let de_flood = names(active_attribution(
            Some(ProviderId::Dwd),
            UsedSources { flood: true, ..UsedSources::default() },
        ));
        assert!(de_flood.iter().any(|n| n.contains("PEGELONLINE")), "{de_flood:?}");
        let pl_no_flood = names(active_attribution(Some(ProviderId::Imgw), UsedSources::default()));
        assert!(!pl_no_flood.iter().any(|n| n.contains("Open-Meteo")), "{pl_no_flood:?}");
    }

    #[test]
    fn phase2_provider_capabilities_and_attribution() {
        let lt = capabilities_for(54.687, 25.283);
        assert_eq!(resolve(54.687, 25.283), ProviderId::Lhmt);
        assert!(lt.station && lt.history && lt.warnings && lt.warning_map);
        assert!(!lt.report && !lt.flood);
        let names = |id, used| -> Vec<String> {
            active_attribution(Some(id), used).into_iter().map(|(n, _)| n.to_string()).collect()
        };
        let lt_names = names(ProviderId::Lhmt, UsedSources { alerts: true, ..UsedSources::default() });
        assert!(lt_names.iter().any(|n| n.contains("LHMT / Meteo.lt")), "{lt_names:?}");
        assert!(lt_names.iter().any(|n| n.contains("MeteoAlarm")), "{lt_names:?}");

        let lu = capabilities_for(49.6116, 6.1319);
        assert_eq!(resolve(49.6116, 6.1319), ProviderId::MeteoLux);
        assert!(lu.station && lu.report && lu.warnings && lu.warning_map);
        assert!(!lu.history);
        let lu_names = names(ProviderId::MeteoLux, UsedSources { alerts: true, ..UsedSources::default() });
        assert!(lu_names.iter().any(|n| n.contains("MeteoLux / ANA")), "{lu_names:?}");
        assert!(lu_names.iter().any(|n| n.contains("MeteoAlarm")), "{lu_names:?}");

        let hk = capabilities_for(22.302, 114.174);
        assert_eq!(resolve(22.302, 114.174), ProviderId::Hko);
        assert!(hk.station && hk.report && hk.warnings && hk.history);
        assert!(!hk.warning_map && !hk.rain_nowcast);
        let hk_names = names(ProviderId::Hko, UsedSources { hourly_open_meteo: true, ..UsedSources::default() });
        assert!(hk_names.iter().any(|n| n.contains("Hong Kong Observatory")), "{hk_names:?}");
        assert!(hk_names.iter().any(|n| n.contains("Open-Meteo")), "{hk_names:?}");

        let sg = capabilities_for(1.3521, 103.8198);
        assert_eq!(resolve(1.3521, 103.8198), ProviderId::Nea);
        assert!(sg.station && sg.rain_nowcast && sg.history);
        assert!(!sg.warnings && !sg.warning_map);
        let sg_names = names(ProviderId::Nea, UsedSources { hourly_open_meteo: true, ..UsedSources::default() });
        assert!(sg_names.iter().any(|n| n.contains("NEA / MSS")), "{sg_names:?}");
        assert!(sg_names.iter().any(|n| n.contains("Open-Meteo")), "{sg_names:?}");
    }

    #[test]
    fn phase3_provider_capabilities_and_attribution() {
        let cz = capabilities_for(50.0755, 14.4378);
        assert_eq!(resolve(50.0755, 14.4378), ProviderId::Chmi);
        assert!(cz.station && cz.radar && cz.rain_nowcast && cz.warnings && cz.warning_map);
        assert!(cz.history && cz.report);
        assert!(!cz.pollen && !cz.biowetter && !cz.fire_danger && !cz.flood);

        let hr = capabilities_for(45.815, 15.9819);
        assert_eq!(resolve(45.815, 15.9819), ProviderId::Dhmz);
        assert!(hr.station && hr.warnings && hr.warning_map && hr.biowetter && hr.fire_danger);
        assert!(!hr.history && !hr.report && !hr.radar);
        assert_eq!(hr.forecast_days, 7);

        let si = capabilities_for(46.0569, 14.5058);
        assert_eq!(resolve(46.0569, 14.5058), ProviderId::Arso);
        assert!(si.station && si.radar && si.warnings && si.warning_map && si.report);
        assert!(!si.rain_nowcast && !si.history && si.horizon_extend);
        assert_eq!(si.forecast_days, 5);

        let is = capabilities_for(64.1466, -21.9426);
        assert_eq!(resolve(64.1466, -21.9426), ProviderId::Imo);
        assert!(is.station && is.warnings && is.warning_map && is.history);
        assert!(!is.radar && !is.rain_nowcast && !is.report && is.forecast_days == 10);

        let names = |id, used| -> Vec<String> {
            active_attribution(Some(id), used).into_iter().map(|(n, _)| n.to_string()).collect()
        };
        let cz_names = names(
            ProviderId::Chmi,
            UsedSources { alerts: true, hourly_open_meteo: true, ..UsedSources::default() },
        );
        assert!(cz_names.iter().any(|n| n.contains("ČHMÚ")), "{cz_names:?}");
        assert!(cz_names.iter().any(|n| n.contains("MeteoAlarm")), "{cz_names:?}");
        assert!(cz_names.iter().any(|n| n.contains("Open-Meteo")), "{cz_names:?}");
        let hr_names = names(ProviderId::Dhmz, UsedSources { alerts: true, ..UsedSources::default() });
        assert!(hr_names.iter().any(|n| n.contains("DHMZ")), "{hr_names:?}");
        assert!(hr_names.iter().any(|n| n.contains("MeteoAlarm")), "{hr_names:?}");
        let si_names = names(
            ProviderId::Arso,
            UsedSources { alerts: true, hourly_open_meteo: true, ..UsedSources::default() },
        );
        assert!(si_names.iter().any(|n| n.contains("ARSO")), "{si_names:?}");
        assert!(si_names.iter().any(|n| n.contains("MeteoAlarm")), "{si_names:?}");
        assert!(si_names.iter().any(|n| n.contains("Open-Meteo")), "{si_names:?}");
        let is_names = names(ProviderId::Imo, UsedSources { alerts: true, ..UsedSources::default() });
        assert!(is_names.iter().any(|n| n.contains("IMO")), "{is_names:?}");
        assert!(!is_names.iter().any(|n| n.contains("MeteoAlarm")), "{is_names:?}");

        let winter = crate::api::parse_ts("2026-01-15T12:00:00Z").unwrap().with_timezone(&Utc);
        let summer = crate::api::parse_ts("2026-07-15T12:00:00Z").unwrap().with_timezone(&Utc);
        assert_eq!(local_offset(ProviderId::Chmi, 50.0, 14.4, winter).local_minus_utc(), 3600);
        assert_eq!(local_offset(ProviderId::Chmi, 50.0, 14.4, summer).local_minus_utc(), 7200);
        assert_eq!(local_offset(ProviderId::Dhmz, 45.8, 15.9, winter).local_minus_utc(), 3600);
        assert_eq!(local_offset(ProviderId::Dhmz, 45.8, 15.9, summer).local_minus_utc(), 7200);
        assert_eq!(local_offset(ProviderId::Arso, 46.0, 14.5, winter).local_minus_utc(), 3600);
        assert_eq!(local_offset(ProviderId::Arso, 46.0, 14.5, summer).local_minus_utc(), 7200);
        assert_eq!(local_offset(ProviderId::Imo, 64.1, -21.9, winter).local_minus_utc(), 0);
        assert_eq!(local_offset(ProviderId::Imo, 64.1, -21.9, summer).local_minus_utc(), 0);
    }

    #[test]
    fn phase4_provider_capabilities_and_attribution() {
        let be = capabilities_for(50.8503, 4.3517);
        assert_eq!(resolve(50.8503, 4.3517), ProviderId::Rmi);
        assert!(be.station && be.warnings && be.warning_map && be.history);
        assert!(!be.report && !be.radar && be.forecast_days == 10);

        let ee = capabilities_for(59.437, 24.754);
        assert_eq!(resolve(59.437, 24.754), ProviderId::Ilmateenistus);
        assert!(ee.station && ee.warnings && ee.warning_map && ee.report);
        assert!(!ee.history && !ee.radar && ee.forecast_days == 10);

        let ro = capabilities_for(44.4268, 26.1025);
        assert_eq!(resolve(44.4268, 26.1025), ProviderId::Anm);
        assert!(ro.station && ro.warnings && ro.warning_map);
        assert!(!ro.history && !ro.report && ro.forecast_days == 10);

        let it = capabilities_for(41.9028, 12.4964);
        assert_eq!(resolve(41.9028, 12.4964), ProviderId::Dpc);
        assert!(!it.station && it.radar && it.warnings && it.warning_map && it.history);
        assert_eq!(it.forecast_days, 10);

        let names = |id, used| -> Vec<String> {
            active_attribution(Some(id), used).into_iter().map(|(n, _)| n.to_string()).collect()
        };
        let be_names = names(ProviderId::Rmi, UsedSources { alerts: true, hourly_open_meteo: true, ..UsedSources::default() });
        assert!(be_names.iter().any(|n| n.contains("RMI / KMI Belgium")), "{be_names:?}");
        assert!(be_names.iter().any(|n| n.contains("MeteoAlarm")), "{be_names:?}");
        assert!(be_names.iter().any(|n| n.contains("Open-Meteo")), "{be_names:?}");
        let ee_names = names(ProviderId::Ilmateenistus, UsedSources { alerts: true, hourly_open_meteo: true, ..UsedSources::default() });
        assert!(ee_names.iter().any(|n| n.contains("Estonian Environment Agency")), "{ee_names:?}");
        assert!(ee_names.iter().any(|n| n.contains("MeteoAlarm")), "{ee_names:?}");
        assert!(ee_names.iter().any(|n| n.contains("Open-Meteo")), "{ee_names:?}");
        let ro_names = names(ProviderId::Anm, UsedSources { alerts: true, hourly_open_meteo: true, ..UsedSources::default() });
        assert!(ro_names.iter().any(|n| n.contains("Administrația Națională de Meteorologie")), "{ro_names:?}");
        assert!(ro_names.iter().any(|n| n.contains("MeteoAlarm")), "{ro_names:?}");
        let it_names = names(ProviderId::Dpc, UsedSources { alerts: true, hourly_open_meteo: true, ..UsedSources::default() });
        assert!(it_names.iter().any(|n| n.contains("Radar-DPC")), "{it_names:?}");
        assert!(it_names.iter().any(|n| n.contains("MeteoAlarm")), "{it_names:?}");
        assert!(it_names.iter().any(|n| n.contains("OpenFreeMap")), "{it_names:?}");

        let winter = crate::api::parse_ts("2026-01-15T12:00:00Z").unwrap().with_timezone(&Utc);
        let summer = crate::api::parse_ts("2026-07-15T12:00:00Z").unwrap().with_timezone(&Utc);
        assert_eq!(local_offset(ProviderId::Rmi, 50.85, 4.35, winter).local_minus_utc(), 3600);
        assert_eq!(local_offset(ProviderId::Rmi, 50.85, 4.35, summer).local_minus_utc(), 7200);
        assert_eq!(local_offset(ProviderId::Ilmateenistus, 59.4, 24.7, winter).local_minus_utc(), 7200);
        assert_eq!(local_offset(ProviderId::Ilmateenistus, 59.4, 24.7, summer).local_minus_utc(), 10800);
        assert_eq!(local_offset(ProviderId::Anm, 44.4, 26.1, winter).local_minus_utc(), 7200);
        assert_eq!(local_offset(ProviderId::Anm, 44.4, 26.1, summer).local_minus_utc(), 10800);
        assert_eq!(local_offset(ProviderId::Dpc, 41.9, 12.5, winter).local_minus_utc(), 3600);
        assert_eq!(local_offset(ProviderId::Dpc, 41.9, 12.5, summer).local_minus_utc(), 7200);
    }

    #[test]
    #[ignore = "network: live Met Éireann and IMGW endpoints"]
    fn live_met_eireann_and_imgw() {
        let ie = met_eireann::weather(53.27, -9.04).expect("ie forecast");
        assert!(ie.weather.len() >= 48, "ie hours: {}", ie.weather.len());
        assert!(ie.weather.iter().any(|r| r.precipitation.is_some()));
        let ie_cur = met_eireann::current_weather(53.27, -9.04).expect("ie current");
        assert!(ie_cur.weather.temperature.is_some());
        let ie_report = met_eireann::report(53.27, -9.04).expect("ie report");
        assert!(ie_report.is_some_and(|r| !r.forecasts.is_empty()));
        let _ = met_eireann::alerts(53.27, -9.04).expect("ie alerts");
        let pl = imgw::weather(52.23, 21.01).expect("pl forecast");
        assert!(pl.hourly_open_meteo && pl.weather.len() >= 48, "pl hours: {}", pl.weather.len());
        let pl_cur = imgw::current_weather(52.23, 21.01).expect("pl current");
        assert!(pl_cur.weather.temperature.is_some());
        assert!(pl_cur.sources[0].station_name.is_some());
        let _ = imgw::alerts(52.23, 21.01).expect("pl alerts");
        let _ = imgw::hydro_report(52.23, 21.01).expect("pl hydro");
    }

    #[test]
    fn swiss_places_get_meteoswiss_with_meteoalarm_and_open_meteo_hourly() {
        let caps = capabilities_for(47.377, 8.542);
        assert!(caps.station && caps.warnings && caps.warning_map && caps.history && caps.pollen);
        assert_eq!(caps.forecast_days, 9);
        assert!(!caps.radar && !caps.biowetter && !caps.map_layers);
        let names = |list: Vec<(&'static str, &'static str)>| {
            list.into_iter().map(|(name, _)| name).collect::<Vec<_>>()
        };
        let credit = names(active_attribution(
            Some(ProviderId::MeteoSwiss),
            UsedSources { alerts: true, hourly_open_meteo: true, confidence: true, ..UsedSources::default() },
        ));
        assert!(credit.iter().any(|n| n.contains("MeteoSwiss")), "{credit:?}");
        assert!(credit.iter().any(|n| n.contains("MeteoAlarm")), "{credit:?}");
        assert!(credit.iter().any(|n| n.contains("Open-Meteo")), "{credit:?}");
        let plain = names(active_attribution(Some(ProviderId::MeteoSwiss), UsedSources::default()));
        assert!(!plain.iter().any(|n| n.contains("MeteoAlarm")), "{plain:?}");
        assert!(!plain.iter().any(|n| n.contains("Open-Meteo")), "{plain:?}");
    }

    #[test]
    fn flood_credits_pegelonline_only_when_the_tile_is_shown() {
        let names = |list: Vec<(&'static str, &'static str)>| {
            list.into_iter().map(|(name, _)| name).collect::<Vec<_>>()
        };
        let with_flood = names(active_attribution(
            Some(ProviderId::Dwd),
            UsedSources { flood: true, ..UsedSources::default() },
        ));
        assert!(with_flood.iter().any(|n| n.contains("PEGELONLINE")), "{with_flood:?}");
        let without = names(active_attribution(Some(ProviderId::Dwd), UsedSources::default()));
        assert!(!without.iter().any(|n| n.contains("PEGELONLINE")), "{without:?}");
    }

    #[test]
    fn meteoalarm_fills_warnings_only_where_a_feed_exists() {
        let dk = capabilities_for(55.676, 12.568);
        assert!(dk.warnings && dk.warning_map, "Denmark uses the MeteoAlarm feed");
        let gl = capabilities_for(64.181, -51.694);
        assert!(!gl.warnings && !gl.warning_map, "Greenland has no MeteoAlarm feed");
        assert!(gl.lightning_map, "the lightning map stays");
        let paris = capabilities_for(48.857, 2.352);
        assert!(paris.warnings && paris.warning_map, "Paris uses the MeteoAlarm feed");
        let tokyo = capabilities_for(35.680, 139.690);
        assert!(!tokyo.warnings && !tokyo.warning_map);
        assert!(!tokyo.has_map());
    }

    #[test]
    fn meteoalarm_credits_follow_loaded_alerts() {
        let names = |list: Vec<(&'static str, &'static str)>| {
            list.into_iter().map(|(name, _)| name).collect::<Vec<_>>()
        };
        let dk = names(active_attribution(
            Some(ProviderId::Dmi),
            UsedSources { alerts: true, ..UsedSources::default() },
        ));
        assert!(dk.iter().any(|n| n.contains("MeteoAlarm")), "{dk:?}");
        let dk_dry = names(active_attribution(Some(ProviderId::Dmi), UsedSources::default()));
        assert!(!dk_dry.iter().any(|n| n.contains("MeteoAlarm")), "{dk_dry:?}");
        let paris = names(active_attribution(
            Some(ProviderId::OpenMeteo),
            UsedSources { alerts: true, ..UsedSources::default() },
        ));
        assert!(paris.iter().any(|n| n.contains("MeteoAlarm")), "{paris:?}");
        // Most members publish no polygons: alerts without a visible map must
        // not credit the map tiles.
        assert!(!paris.iter().any(|n| n.contains("OpenFreeMap")), "{paris:?}");
        let paris_map = names(active_attribution(
            Some(ProviderId::OpenMeteo),
            UsedSources { alerts: true, map: true, ..UsedSources::default() },
        ));
        assert!(paris_map.iter().any(|n| n.contains("OpenFreeMap")), "{paris_map:?}");
        let tokyo = names(active_attribution(Some(ProviderId::OpenMeteo), UsedSources::default()));
        assert!(!tokyo.iter().any(|n| n.contains("OpenFreeMap")), "{tokyo:?}");
    }

    #[test]
    fn map_section_follows_any_map_layer_not_only_radar() {
        // Radar dominates, as before.
        assert!(capabilities(ProviderId::Dwd).has_map());
        assert!(capabilities(ProviderId::Smhi).has_map());
        assert!(capabilities(ProviderId::Nws).has_map());
        assert!(capabilities(ProviderId::Eccc).has_map());
        // No radar, but warning polygons and/or lightning.
        let at = capabilities(ProviderId::GeoSphere);
        assert!(!at.radar && at.warning_map && at.has_map());
        let no = capabilities(ProviderId::MetNo);
        assert!(!no.radar && no.warning_map && no.has_map());
        let dk = capabilities(ProviderId::Dmi);
        assert!(!dk.radar && !dk.warning_map && dk.lightning_map && dk.has_map());
        let fi = capabilities(ProviderId::Fmi);
        assert!(!fi.radar && fi.warning_map && fi.lightning_map && fi.has_map());
        // No map layer at all: the section stays hidden.
        let om = capabilities(ProviderId::OpenMeteo);
        assert!(!om.has_map());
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
        assert_eq!(offset(ProviderId::Lhmt, 54.7, 25.3, winter), 2);
        assert_eq!(offset(ProviderId::Lhmt, 54.7, 25.3, summer), 3);
        assert_eq!(offset(ProviderId::MeteoLux, 49.6, 6.1, winter), 1);
        assert_eq!(offset(ProviderId::MeteoLux, 49.6, 6.1, summer), 2);
        assert_eq!(offset(ProviderId::Hko, 22.3, 114.2, winter), 8);
        assert_eq!(offset(ProviderId::Nea, 1.35, 103.8, summer), 8);
    }

    #[test]
    fn local_date_uses_place_offset_not_utc_fallback() {
        use chrono::NaiveDate;
        let late = crate::api::parse_ts("2026-12-17T23:30:00Z").unwrap().with_timezone(&Utc);
        // Paris is UTC+1 in winter, so 23:30 UTC is already 18 December.
        assert_eq!(
            local_date(48.8566, 2.3522, late),
            NaiveDate::from_ymd_opt(2026, 12, 18).unwrap()
        );
        assert_eq!(
            local_date(52.52, 13.405, late),
            NaiveDate::from_ymd_opt(2026, 12, 18).unwrap()
        );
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
