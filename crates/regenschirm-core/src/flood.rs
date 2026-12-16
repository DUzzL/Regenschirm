//! River gauge levels from PEGELONLINE (WSV, DL-DE-Zero-2.0).
//!
//! PEGELONLINE has no official flood report levels; `stateMnwMhw` only
//! compares the current level with the mean high-water mark. The report is
//! therefore only returned when the nearest gauge reporting high water within
//! 50 km is above that mark, and the UI labels it as high water, not as an
//! official warning.

use crate::api::{ApiResult, get_json_url_limited};
use chrono::{DateTime, Duration, Utc};
use serde::Deserialize;

const BASE: &str = "https://www.pegelonline.wsv.de/webservices/rest-api/v2/stations.json";
const BODY_LIMIT: u64 = 4 * 1024 * 1024;
const SEARCH_RADIUS_KM: u32 = 50;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Station {
    shortname: String,
    latitude: f64,
    longitude: f64,
    water: Water,
    #[serde(default)]
    timeseries: Vec<Series>,
}

#[derive(Debug, Clone, Deserialize)]
struct Water {
    shortname: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Series {
    shortname: String,
    unit: String,
    #[serde(default)]
    current_measurement: Option<Measurement>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Measurement {
    value: Option<f64>,
    timestamp: String,
    #[serde(default)]
    state_mnw_mhw: Option<String>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FloodReport {
    pub station: String,
    pub water: String,
    pub level: f64,
    pub unit: String,
    pub updated: String,
}

pub fn report(lat: f64, lon: f64) -> ApiResult<Option<FloodReport>> {
    // PEGELONLINE is a German service: never query it for other providers.
    if !crate::provider::capabilities_for(lat, lon).flood {
        return Ok(None);
    }
    let params = vec![
        ("latitude", format!("{lat:.3}")),
        ("longitude", format!("{lon:.3}")),
        ("radius", SEARCH_RADIUS_KM.to_string()),
        ("includeTimeseries", "true".to_string()),
        ("includeCurrentMeasurement", "true".to_string()),
    ];
    let stations: Vec<Station> = get_json_url_limited(BASE, &params, BODY_LIMIT)?;
    Ok(nearest_high(stations, lat, lon, Utc::now()))
}

fn nearest_high(stations: Vec<Station>, lat: f64, lon: f64, now: DateTime<Utc>) -> Option<FloodReport> {
    let mut candidates: Vec<(f64, FloodReport)> = stations
        .into_iter()
        .filter_map(|station| {
            let series = station.timeseries.iter().find(|s| s.shortname == "W")?;
            let measurement = series.current_measurement.as_ref()?;
            if measurement.state_mnw_mhw.as_deref() != Some("high") {
                return None;
            }
            // A gauge that stopped transmitting keeps its last state; a reading
            // older than 6 h (or from the future) is not a current water level.
            let at = crate::api::parse_ts(&measurement.timestamp)?.with_timezone(&Utc);
            let age = now.signed_duration_since(at);
            if age > Duration::hours(6) || age < -Duration::minutes(15) {
                return None;
            }
            let level = measurement.value?;
            let distance =
                crate::pollen::distance_km(lat, lon, station.latitude, station.longitude);
            Some((distance, FloodReport {
                station: station.shortname,
                water: station.water.shortname,
                level,
                unit: series.unit.clone(),
                updated: measurement.timestamp.clone(),
            }))
        })
        .collect();
    candidates.sort_by(|a, b| a.0.total_cmp(&b.0));
    candidates.into_iter().next().map(|(_, report)| report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_german_places_never_query_pegelonline() {
        assert!(report(48.2, 16.37).unwrap().is_none(), "Vienna (GeoSphere)");
        assert!(report(47.56, 7.59).unwrap().is_none(), "Basel (Open-Meteo)");
    }

    /// Fixture measurement time: 2026-12-14T22:30:00+01:00.
    fn fixture_now() -> DateTime<Utc> {
        crate::api::parse_ts("2026-12-14T22:30:00+01:00").unwrap().with_timezone(&Utc)
    }

    #[test]
    fn high_water_is_reported_for_the_nearest_gauge() {
        let stations: Vec<Station> = serde_json::from_str(include_str!(
            "../../../tests/fixtures/pegelonline_high.json"
        ))
        .unwrap();
        let report = nearest_high(stations, 51.05, 13.74, fixture_now()).expect("high water");
        assert_eq!(report.station, "DRESDEN");
        assert_eq!(report.water, "ELBE");
        assert_eq!(report.level, 480.0);
        assert_eq!(report.unit, "cm");
    }

    #[test]
    fn stale_high_water_reading_expires() {
        let stations: Vec<Station> = serde_json::from_str(include_str!(
            "../../../tests/fixtures/pegelonline_high.json"
        ))
        .unwrap();
        // Seven hours after the fixture timestamp the gauge is frozen: no tile.
        assert!(nearest_high(stations.clone(), 51.05, 13.74, fixture_now() + Duration::hours(7)).is_none());
        // Ten minutes before the reading is fine (clock skew tolerance).
        assert!(nearest_high(stations, 51.05, 13.74, fixture_now() - Duration::minutes(10)).is_some());
    }

    #[test]
    fn normal_station_never_produces_a_tile() {
        let stations: Vec<Station> = serde_json::from_str(include_str!(
            "../../../tests/fixtures/pegelonline_normal.json"
        ))
        .unwrap();
        assert!(nearest_high(stations, 51.05, 13.74, fixture_now()).is_none());
    }

    #[test]
    fn a_farther_high_gauge_wins_when_the_near_one_is_normal() {
        let stations: Vec<Station> = serde_json::from_str(include_str!(
            "../../../tests/fixtures/pegelonline_high.json"
        ))
        .unwrap();
        // 30 km east of Dresden: the nearer high gauge is still the nearest.
        let report = nearest_high(stations, 51.05, 14.1, fixture_now()).expect("high water");
        assert_eq!(report.station, "DRESDEN");
    }
}
