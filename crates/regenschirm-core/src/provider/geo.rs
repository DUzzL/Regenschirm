//! Offline country resolution for the active weather provider.
//!
//! Natural Earth 1:50m country rings (public domain) are checked first;
//! a coarse coastline can cut a harbour by a few km, so a point no ring
//! contains falls back to the nearest ring within 3.5 km. Everything
//! else uses the Open-Meteo fallback.

use crate::provider::geo_data::COUNTRIES;
use crate::provider::ProviderId;
use crate::storms::point_in_ring;

/// A 1:50m coastline can sit a few km inland of a harbour city (Copenhagen,
/// Miami); accept land that close before giving up.
const COAST_FALLBACK_KM: f64 = 3.5;
const KM_PER_DEG_LAT: f64 = 111.32;

fn provider_for(code: &str) -> ProviderId {
    match code {
        "DE" => ProviderId::Dwd,
        "AT" => ProviderId::GeoSphere,
        "SE" => ProviderId::Smhi,
        "NO" => ProviderId::MetNo,
        "DK" | "GL" => ProviderId::Dmi,
        "FI" => ProviderId::Fmi,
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

/// Distance in km from a coordinate to a `(lat, lon)` ring.
fn ring_distance_km(lat: f64, lon: f64, ring: &[(f64, f64)]) -> f64 {
    let cos_lat = lat.to_radians().cos().abs().max(1e-6);
    let mut best = f64::INFINITY;
    for pair in ring.windows(2) {
        let (ay, ax) = pair[0];
        let (by, bx) = pair[1];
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
        for ring in rings.iter() {
            let distance = ring_distance_km(lat, lon, ring);
            if distance < best_km {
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
            ((47.377, 8.542), ProviderId::OpenMeteo), // Zurich
            ((47.559, 7.588), ProviderId::OpenMeteo), // Basel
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
}
