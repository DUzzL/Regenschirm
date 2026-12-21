//! Provider identity and geographic routing for a location.
//!
//! `ProviderId` is the routing token shared by capabilities, fetch
//! dispatch, attribution and timezone rules. The actual country lookup
//! lives in `geo::resolve` (offline country rings); this module only names
//! the services and exposes their stable keys and display names.

use super::geo;

/// Every supported national weather service plus the global `OpenMeteo`
/// fallback. Variants are matched exhaustively in `capabilities` and
/// `fetch`, so adding one is a deliberate cross-file change.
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
    Jma,
    HungaroMet,
    Knmi,
    Ipma,
    Lvgmc,
    Bmkg,
    Ims,
    OpenMeteo,
}

impl ProviderId {
    /// Stable lowercase key used in tests and the resolution grid hash.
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
            Self::Jma => "jma",
            Self::HungaroMet => "hungaromet",
            Self::Knmi => "knmi",
            Self::Ipma => "ipma",
            Self::Lvgmc => "lvgmc",
            Self::Bmkg => "bmkg",
            Self::Ims => "ims",
            Self::OpenMeteo => "openmeteo",
        }
    }

    /// Human-readable service name shown in source labels and credits.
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
            Self::Jma => "Japan Meteorological Agency (JMA)",
            Self::HungaroMet => "Hungarian Meteorological Service (HungaroMet)",
            Self::Knmi => "KNMI",
            Self::Ipma => "IPMA (Portugal)",
            Self::Lvgmc => "LVĢMC (Latvia)",
            Self::Bmkg => "BMKG (Indonesia)",
            Self::Ims => "Israel Meteorological Service (IMS)",
            Self::OpenMeteo => "Open-Meteo",
        }
    }
}

/// Route a coordinate to its provider; unknown or ocean points fall back
/// to `OpenMeteo`. All routing policy lives in `geo::resolve`.
pub fn resolve(lat: f64, lon: f64) -> ProviderId {
    geo::resolve(lat, lon)
}
