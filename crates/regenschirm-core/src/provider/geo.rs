//! Offline country resolution for the active weather provider.
//!
//! Natural Earth 1:50m country rings (public domain) are checked first;
//! a coarse coastline can cut a harbour by a few km, so a point no ring
//! contains falls back to the nearest ring within 3.5 km. Everything
//! else uses the Open-Meteo fallback.

use crate::provider::geo_data::COUNTRIES;
use crate::provider::geo_eu_data::EU_COUNTRIES;
use crate::provider::ProviderId;
use crate::storms::point_in_ring;

/// A 1:50m coastline can sit a few km inland of a harbour city (Copenhagen,
/// Miami); accept land that close before giving up.
const COAST_FALLBACK_KM: f64 = 3.5;
/// Near-exact national boundaries (swisstopo for CH, OSI for IE, OSM for PL)
/// only tolerate their simplification error; the coastline fallback would
/// pull neighbouring towns into the wrong country. PL rings are accurate
/// enough that all Polish border towns lie inside, so only a tiny tolerance
/// is needed.
fn border_fallback_km(code: &str) -> Option<f64> {
    match code {
        "CH" | "IE" => Some(0.2),
        "PL" => Some(0.1),
        _ => None,
    }
}
/// Feed lookup only: the 0.01-degree European rings are coarser than the
/// provider polygons and small islands lose their coast; weather routing
/// keeps the tighter tolerance above.
const FEED_FALLBACK_KM: f64 = 10.0;
const KM_PER_DEG_LAT: f64 = 111.32;

fn provider_for(code: &str) -> ProviderId {
    match code {
        "DE" => ProviderId::Dwd,
        "AT" => ProviderId::GeoSphere,
        "SE" => ProviderId::Smhi,
        "NO" => ProviderId::MetNo,
        "DK" | "GL" => ProviderId::Dmi,
        "FI" => ProviderId::Fmi,
        "CH" => ProviderId::MeteoSwiss,
        "IE" => ProviderId::MetEireann,
        "PL" => ProviderId::Imgw,
        "CA" => ProviderId::Eccc,
        "US" | "PR" => ProviderId::Nws,
        _ => ProviderId::OpenMeteo,
    }
}

fn in_bbox(lat: f64, lon: f64, bbox: (f64, f64, f64, f64), pad: f64) -> bool {
    let (min_lat, min_lon, max_lat, max_lon) = bbox;
    (min_lat - pad..=max_lat + pad).contains(&lat)
        && (min_lon - pad..=max_lon + pad).contains(&lon)
}

/// Distance in km from a coordinate to a closed `(lat, lon)` ring. Rings do not
/// repeat their first vertex, so the closing edge is included explicitly.
fn ring_distance_km(lat: f64, lon: f64, ring: &[(f64, f64)]) -> f64 {
    if ring.is_empty() {
        return f64::INFINITY;
    }
    let cos_lat = lat.to_radians().cos().abs().max(1e-6);
    let mut best = f64::INFINITY;
    for i in 0..ring.len() {
        let (ay, ax) = ring[i];
        let (by, bx) = ring[(i + 1) % ring.len()];
        let (dx, dy) = (bx - ax, by - ay);
        let denom = dx * dx + dy * dy;
        let t = if denom <= f64::EPSILON {
            0.0
        } else {
            (((lon - ax) * dx + (lat - ay) * dy) / denom).clamp(0.0, 1.0)
        };
        let (px, py) = (ax + t * dx, ay + t * dy);
        let distance = ((lon - px) * cos_lat).hypot(lat - py);
        best = best.min(distance);
    }
    best * KM_PER_DEG_LAT
}

/// ISO 3166-1 alpha-2 code of the country containing `(lat, lon)`.
///
/// Provider countries come first (they define routing); the European rings
/// only exist for the MeteoAlarm feed lookup. A point up to the coastline
/// tolerance away from a ring belongs to that country, so harbour cities and
/// small islands do not lose their feed.
pub fn country_code(lat: f64, lon: f64) -> Option<&'static str> {
    for (code, bbox, rings) in COUNTRIES.iter().chain(EU_COUNTRIES.iter()) {
        if !in_bbox(lat, lon, *bbox, 0.0) {
            continue;
        }
        if rings.iter().any(|ring| point_in_ring(lat, lon, ring)) {
            return Some(code);
        }
    }
    let mut best: Option<(&'static str, f64)> = None;
    for (code, bbox, rings) in COUNTRIES.iter().chain(EU_COUNTRIES.iter()) {
        if !in_bbox(lat, lon, *bbox, 0.05) {
            continue;
        }
        for ring in rings.iter() {
            let distance = ring_distance_km(lat, lon, ring);
            if best.is_none_or(|(_, best_km)| distance < best_km) {
                best = Some((code, distance));
            }
        }
    }
    best.filter(|(_, distance)| *distance <= FEED_FALLBACK_KM).map(|(code, _)| code)
}

pub fn resolve(lat: f64, lon: f64) -> ProviderId {
    for (code, bbox, rings) in COUNTRIES {
        if !in_bbox(lat, lon, *bbox, 0.0) {
            continue;
        }
        if rings.iter().any(|ring| point_in_ring(lat, lon, ring)) {
            return provider_for(code);
        }
    }
    let mut best_provider = ProviderId::OpenMeteo;
    let mut best_km = COAST_FALLBACK_KM;
    for (code, bbox, rings) in COUNTRIES {
        if !in_bbox(lat, lon, *bbox, 0.05) {
            continue;
        }
        let limit = border_fallback_km(code).unwrap_or(COAST_FALLBACK_KM);
        for ring in rings.iter() {
            let distance = ring_distance_km(lat, lon, ring);
            if distance < best_km && distance <= limit {
                best_km = distance;
                best_provider = provider_for(code);
            }
        }
    }
    best_provider
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_capitals_coasts_and_falls_back() {
        let cases = [
            ((52.52, 13.405), ProviderId::Dwd),
            ((48.137, 11.575), ProviderId::Dwd),
            ((54.784, 9.437), ProviderId::Dwd),   // Flensburg, coast
            ((53.868, 8.699), ProviderId::Dwd),   // Cuxhaven
            ((47.663, 9.175), ProviderId::Dwd),   // Konstanz, border
            ((48.21, 16.37), ProviderId::GeoSphere),
            ((47.503, 9.749), ProviderId::GeoSphere), // Bregenz
            ((59.329, 18.069), ProviderId::Smhi), // Stockholm, islands
            ((55.605, 13.0), ProviderId::Smhi),   // Malmö
            ((57.639, 18.296), ProviderId::Smhi), // Visby
            ((59.914, 10.752), ProviderId::MetNo),
            ((69.649, 18.956), ProviderId::MetNo), // Tromsø
            ((78.223, 15.646), ProviderId::MetNo), // Svalbard
            ((55.676, 12.568), ProviderId::Dmi),  // Copenhagen
            ((55.099, 14.706), ProviderId::Dmi),  // Bornholm
            ((64.181, -51.694), ProviderId::Dmi), // Nuuk
            ((60.169, 24.938), ProviderId::Fmi),
            ((68.656, 27.54), ProviderId::Fmi),
            ((43.653, -79.383), ProviderId::Eccc),
            ((42.314, -83.036), ProviderId::Eccc), // Windsor
            ((44.648, -63.575), ProviderId::Eccc), // Halifax
            ((47.561, -52.712), ProviderId::Eccc), // St. John's
            ((40.713, -74.006), ProviderId::Nws),
            ((25.762, -80.192), ProviderId::Nws),  // Miami
            ((42.331, -83.046), ProviderId::Nws),  // Detroit
            ((21.307, -157.858), ProviderId::Nws), // Honolulu
            ((61.218, -149.9), ProviderId::Nws),   // Anchorage
            ((48.85, 2.35), ProviderId::OpenMeteo),
            ((47.377, 8.542), ProviderId::MeteoSwiss), // Zurich
            ((47.559, 7.588), ProviderId::MeteoSwiss), // Basel
            ((46.004, 8.960), ProviderId::MeteoSwiss), // Lugano
            ((47.646, 9.178), ProviderId::MeteoSwiss), // Kreuzlingen
            ((53.349, -6.260), ProviderId::MetEireann), // Dublin
            ((51.898, -8.475), ProviderId::MetEireann), // Cork
            ((54.009, -6.405), ProviderId::MetEireann), // Dundalk
            ((54.833, -7.479), ProviderId::MetEireann), // Lifford, border
            ((54.997, -7.309), ProviderId::OpenMeteo),  // Derry, Northern Ireland
            ((54.175, -6.340), ProviderId::OpenMeteo),  // Newry, Northern Ireland
            ((54.823, -7.469), ProviderId::OpenMeteo),  // Strabane, Northern Ireland
            ((54.597, -5.930), ProviderId::OpenMeteo),  // Belfast, Northern Ireland
            ((56.5428, 16.6643), ProviderId::Smhi), // 0.88 km off Öland, across the ring seam
            ((54.0033, 14.1303), ProviderId::Dwd),  // 1.25 km off Usedom, across the ring seam
            ((52.230, 21.011), ProviderId::Imgw), // Warsaw
            ((50.062, 19.937), ProviderId::Imgw), // Kraków
            ((49.749, 18.633), ProviderId::Imgw), // Cieszyn, border
            ((53.827, 14.336), ProviderId::Imgw), // Świnoujście
            ((51.148, 15.008), ProviderId::Imgw), // Zgorzelec, border
            ((51.155, 14.988), ProviderId::Dwd),  // Görlitz, Germany
            ((47.141, 9.521), ProviderId::OpenMeteo), // Vaduz
            ((64.146, -21.942), ProviderId::OpenMeteo), // Reykjavik
            ((35.68, 139.69), ProviderId::OpenMeteo),
        ];
        for ((lat, lon), want) in cases {
            assert_eq!(resolve(lat, lon), want, "{lat},{lon}");
        }
    }

    #[test]
    fn ocean_far_from_land_falls_back() {
        assert_eq!(resolve(0.0, -30.0), ProviderId::OpenMeteo);
        assert_eq!(resolve(-45.0, 90.0), ProviderId::OpenMeteo);
    }

    #[test]
    fn country_code_covers_meteoalarm_countries() {
        let cases = [
            ((48.857, 2.352), Some("FR")),   // Paris
            ((52.370, 4.900), Some("NL")),   // Amsterdam
            ((40.417, -3.704), Some("ES")),  // Madrid
            ((41.900, 12.500), Some("IT")),  // Rome
            ((51.507, -0.128), Some("GB")),  // London
            ((50.075, 14.437), Some("CZ")),  // Prague
            ((52.230, 21.010), Some("PL")),  // Warsaw
            ((47.377, 8.542), Some("CH")),   // Zurich
            ((53.350, -6.260), Some("IE")),  // Dublin
            ((55.676, 12.568), Some("DK")),  // Copenhagen (provider ring)
            ((64.181, -51.694), Some("GL")), // Nuuk (provider ring, no feed)
            ((40.713, -74.006), Some("US")), // provider ring
            ((37.740, -25.670), Some("PT")), // Ponta Delgada, coast tolerance
            ((35.680, 139.690), None),       // Tokyo, no ring near
            ((0.0, -30.0), None),            // mid-Atlantic
        ];
        for ((lat, lon), want) in cases {
            assert_eq!(country_code(lat, lon), want, "{lat},{lon}");
        }
    }
}
