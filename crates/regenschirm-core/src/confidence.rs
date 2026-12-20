//! Opt-in forecast confidence band from the Open-Meteo Ensemble API.
//!
//! The API returns one hourly series per ensemble member (`temperature_2m`,
//! `temperature_2m_member01` …); there are no ready-made percentile fields
//! (requesting `temperature_2m_p10` only returns empty member columns). The
//! 10 % / 90 % band is therefore computed here from all members.

use crate::api::{ApiResult, get_bytes_url};
use crate::provider::open_meteo::stamp;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const ENSEMBLE_URL: &str = "https://ensemble-api.open-meteo.com/v1/ensemble";
const BODY_LIMIT: u64 = 2 * 1024 * 1024;
const MODEL: &str = "icon_seamless";
const DAYS: u8 = 3;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConfidencePoint {
    pub timestamp: String,
    pub p10: f64,
    pub p90: f64,
}

/// Linear-interpolated percentile (R type 7) of sorted finite values.
pub fn percentile(sorted: &[f64], q: f64) -> Option<f64> {
    if sorted.is_empty() {
        return None;
    }
    let q = q.clamp(0.0, 1.0);
    let idx = q * (sorted.len() - 1) as f64;
    let lo = idx.floor() as usize;
    let hi = idx.ceil() as usize;
    let frac = idx - lo as f64;
    Some(sorted[lo] * (1.0 - frac) + sorted[hi] * frac)
}

#[derive(Debug, Deserialize)]
struct EnsembleResponse {
    #[serde(default)]
    utc_offset_seconds: i64,
    #[serde(default)]
    hourly: BTreeMap<String, serde_json::Value>,
}

fn parse_ensemble(json: &str) -> ApiResult<Vec<ConfidencePoint>> {
    let resp: EnsembleResponse =
        serde_json::from_str(json).map_err(|e| format!("parse failed: {e}"))?;
    // Member columns are named temperature_2m and temperature_2m_memberNN;
    // every such column contributes one value per hour to the percentiles.
    let times: Vec<String> = resp
        .hourly
        .get("time")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    let member_series: Vec<Vec<Option<f64>>> = resp
        .hourly
        .iter()
        .filter(|(key, _)| key.starts_with("temperature_2m") && key.as_str() != "time")
        .filter_map(|(_, value)| serde_json::from_value(value.clone()).ok())
        .collect();
    let mut points = Vec::new();
    for (i, time) in times.iter().enumerate() {
        let mut values: Vec<f64> = member_series
            .iter()
            .filter_map(|series| series.get(i).copied().flatten())
            .filter(|v| v.is_finite())
            .collect();
        if values.is_empty() {
            continue;
        }
        values.sort_by(f64::total_cmp);
        let (Some(p10), Some(p90)) = (percentile(&values, 0.1), percentile(&values, 0.9)) else {
            continue;
        };
        points.push(ConfidencePoint {
            timestamp: stamp(time, resp.utc_offset_seconds),
            p10,
            p90,
        });
    }
    if points.is_empty() {
        return Err("ensemble response had no temperature members".to_string());
    }
    Ok(points)
}

/// Hourly 10–90 % temperature band for the next three days.
pub fn fetch(lat: f64, lon: f64) -> ApiResult<Vec<ConfidencePoint>> {
    let params = vec![
        ("latitude", lat.to_string()),
        ("longitude", lon.to_string()),
        ("hourly", "temperature_2m".to_string()),
        ("models", MODEL.to_string()),
        ("forecast_days", DAYS.to_string()),
        ("timezone", "auto".to_string()),
    ];
    let bytes = get_bytes_url(ENSEMBLE_URL, &params, BODY_LIMIT)?;
    let raw = String::from_utf8_lossy(&bytes);
    parse_ensemble(&raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentile_interpolates_and_handles_edges() {
        let vals = [1.0, 2.0, 3.0, 4.0, 5.0];
        assert_eq!(percentile(&vals, 0.0), Some(1.0));
        assert_eq!(percentile(&vals, 1.0), Some(5.0));
        assert_eq!(percentile(&vals, 0.5), Some(3.0));
        assert_eq!(percentile(&vals, 0.25), Some(2.0));
        assert_eq!(percentile(&vals, 0.1), Some(1.4));
        assert_eq!(percentile(&[], 0.5), None);
        assert_eq!(percentile(&[7.0], 0.1), Some(7.0));
    }

    #[test]
    fn ensemble_fixture_gives_member_percentiles_and_roundtrips() {
        let json = include_str!("../../../tests/fixtures/open_meteo_ensemble.json");
        let points = parse_ensemble(json).expect("ensemble");
        assert_eq!(points.len(), 3);
        // 40 members: hour 0 p10 = 1.0, p90 = 1.8; hour 1 p10 = 1.5, p90 = 2.4.
        assert_eq!(points[0].p10, 1.0);
        assert_eq!(points[0].p90, 1.8);
        assert_eq!(points[1].p10, 1.5);
        assert_eq!(points[1].p90, 2.4);
        assert!(points[0].timestamp.starts_with("2026-12-15T00:00:00"));
        assert!(points[0].timestamp.ends_with("+01:00"), "{}", points[0].timestamp);
        // Roundtrip through the cached WeatherResponse shape.
        let response = crate::api::WeatherResponse {
            weather: Vec::new(),
            fallback: false,
            days4_10_open_meteo: false,
            daily: Vec::new(),
            hourly_open_meteo: false,
            confidence: points.clone(),
            confidence_open_meteo: true,
        };
        let text = serde_json::to_string(&response).unwrap();
        let back: crate::api::WeatherResponse = serde_json::from_str(&text).unwrap();
        assert_eq!(back.confidence, points);
        assert!(back.confidence_open_meteo);
    }

    #[test]
    #[ignore = "network: live Open-Meteo ensemble API"]
    fn live_ensemble() {
        let points = fetch(52.52, 13.405).expect("ensemble band");
        assert!(points.len() >= 48, "hours: {}", points.len());
        assert!(points.iter().all(|p| p.p10 <= p.p90));
    }
}
