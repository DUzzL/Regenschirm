//! Aurora visibility: NOAA SWPC OVATION probability grid + 3-day Kp forecast.
//! The score combines the local OVATION probability (or the Kp fallback when
//! the grid has no value) with darkness at the place and the cloud cover.
//!
//! NOAA SWPC data is a work of the US government (public domain).

use crate::api::{ApiResult, parse_ts};
use chrono::{DateTime, Datelike, Duration, NaiveDateTime, Timelike, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const OVATION_URL: &str = "https://services.swpc.noaa.gov/json/ovation_aurora_latest.json";
pub const KP_URL: &str = "https://services.swpc.noaa.gov/products/noaa-planetary-k-index-forecast.json";
const BODY_LIMIT: u64 = 4 * 1024 * 1024;
const CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(1800);

/// Below this score the tile stays hidden (the forecast is effectively empty).
pub const MIN_SCORE: u8 = 10;
/// Equatorward of this latitude aurora displays are practically impossible,
/// even during severe storms; skip the OVATION download there.
pub const MIN_LAT: f64 = 40.0;
/// Notifications need a clearly visible chance at night.
pub const NOTIFY_SCORE: u8 = 40;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KpDay {
    pub date: String,
    pub max_kp: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuroraReport {
    /// 0..100 combined visibility chance (probability/Kp × darkness × sky).
    pub score: u8,
    /// OVATION aurora probability at the nearest 1° grid point, in percent.
    pub probability: Option<f64>,
    pub kp_now: Option<f64>,
    /// Daily maximum Kp for the next three days.
    #[serde(default)]
    pub kp_days: Vec<KpDay>,
    pub cloud_cover: Option<f64>,
}

impl AuroraReport {
    pub fn relevant(&self) -> bool {
        self.score >= MIN_SCORE
    }
}

#[derive(Debug, Deserialize)]
struct Ovation {
    #[serde(default)]
    coordinates: Vec<[f64; 3]>,
}

#[derive(Debug, Deserialize)]
struct KpRaw {
    #[serde(default)]
    time_tag: String,
    #[serde(default)]
    kp: Option<f64>,
}

/// Nearest OVATION grid cell, wrapping longitude across the dateline.
fn nearest_probability(coords: &[[f64; 3]], lat: f64, lon: f64) -> Option<f64> {
    let mut best: Option<(f64, f64)> = None;
    for c in coords {
        let (glon, glat, prob) = (c[0], c[1], c[2]);
        if !glon.is_finite() || !glat.is_finite() || !prob.is_finite() {
            continue;
        }
        let dlon = ((lon - glon + 180.0).rem_euclid(360.0) - 180.0).abs();
        let dlat = (lat - glat).abs();
        let d = dlon * dlon + dlat * dlat;
        if best.is_none_or(|(bd, _)| d < bd) {
            best = Some((d, prob.clamp(0.0, 100.0)));
        }
    }
    best.map(|(_, p)| p)
}

fn parse_kp_time(text: &str) -> Option<DateTime<Utc>> {
    if let Some(ts) = parse_ts(text) {
        return Some(ts.with_timezone(&Utc));
    }
    NaiveDateTime::parse_from_str(text.trim(), "%Y-%m-%dT%H:%M:%S")
        .ok()
        .map(|n| n.and_utc())
}

/// Parses the Kp list into the current 3-hour value and the daily maximum for
/// today and the next two local days (NOAA timestamps are UTC).
fn parse_kp(raw: &[KpRaw], now: DateTime<Utc>, lat: f64, lon: f64) -> (Option<f64>, Vec<KpDay>) {
    let entries: Vec<(DateTime<Utc>, f64)> = raw
        .iter()
        .filter_map(|e| {
            let at = parse_kp_time(&e.time_tag)?;
            let kp = e.kp.filter(|v| v.is_finite())?;
            Some((at, kp))
        })
        .collect();
    // No slot near now means no current Kp; the earliest future slot must not
    // pose as the current value.
    let current_slot = entries
        .iter()
        .filter(|(at, _)| *at <= now + Duration::minutes(90) && *at >= now - Duration::hours(4))
        .max_by_key(|(at, _)| *at);
    let kp_now = current_slot.map(|(_, kp)| *kp);

    let provider = crate::provider::resolve(lat, lon);
    let local_date = |at: DateTime<Utc>| {
        let offset = if provider == crate::provider::ProviderId::OpenMeteo {
            // Open-Meteo weather stamps carry their own offset, so the shared
            // helper returns UTC; approximate the place offset from longitude.
            let hours = (lon / 15.0).round().clamp(-12.0, 14.0) as i32;
            chrono::FixedOffset::east_opt(hours * 3600)
                .unwrap_or_else(|| chrono::FixedOffset::east_opt(0).expect("UTC"))
        } else {
            crate::provider::local_offset(provider, lat, lon, at)
        };
        at.with_timezone(&offset).date_naive()
    };
    let today = local_date(now);
    let mut by_day: BTreeMap<chrono::NaiveDate, f64> = BTreeMap::new();
    for (at, kp) in entries {
        let date = local_date(at);
        if date < today {
            continue;
        }
        by_day
            .entry(date)
            .and_modify(|v| *v = v.max(kp))
            .or_insert(kp);
    }
    let kp_days = by_day
        .into_iter()
        .take(3)
        .map(|(date, max_kp)| KpDay { date: date.to_string(), max_kp })
        .collect();
    (kp_now, kp_days)
}

/// Darkness factor from the approximate solar elevation at the place/time:
/// daylight 0, civil twilight 0.25, nautical twilight 0.6, night 1.0.
pub fn darkness(lat: f64, lon: f64, at: DateTime<Utc>) -> f64 {
    let day = at.ordinal() as f64;
    let decl = 23.44_f64.to_radians() * (2.0 * std::f64::consts::PI * (284.0 + day) / 365.0).sin();
    let utc_hours = at.hour() as f64 + at.minute() as f64 / 60.0 + at.second() as f64 / 3600.0;
    let solar_hours = utc_hours + lon / 15.0;
    let hour_angle = (solar_hours - 12.0) * 15.0_f64.to_radians();
    let lat_r = lat.to_radians();
    let sin_elev = lat_r.sin() * decl.sin() + lat_r.cos() * decl.cos() * hour_angle.cos();
    let elev_deg = sin_elev.clamp(-1.0, 1.0).asin().to_degrees();
    if elev_deg >= 0.0 {
        0.0
    } else if elev_deg >= -6.0 {
        0.25
    } else if elev_deg >= -12.0 {
        0.6
    } else {
        1.0
    }
}

/// Combined 0..100 score. OVATION probability is the primary local signal;
/// when it is missing, Kp is mapped linearly from 2 (no chance) to 9.
/// Darkness and cloud cover scale the result (overcast keeps 25 %).
pub fn score(
    probability_pct: Option<f64>,
    kp: Option<f64>,
    darkness: f64,
    cloud_cover_pct: Option<f64>,
) -> u8 {
    let activity = match probability_pct.filter(|v| v.is_finite()) {
        Some(p) => (p / 100.0).clamp(0.0, 1.0),
        None => match kp.filter(|v| v.is_finite()) {
            Some(k) => ((k - 2.0) / 7.0).clamp(0.0, 1.0),
            None => 0.0,
        },
    };
    let dark = darkness.clamp(0.0, 1.0);
    let sky = match cloud_cover_pct.filter(|v| v.is_finite()) {
        Some(c) => 1.0 - 0.75 * (c / 100.0).clamp(0.0, 1.0),
        None => 1.0,
    };
    (activity * dark * sky * 100.0).round().clamp(0.0, 100.0) as u8
}

pub fn build_report(
    probability: Option<f64>,
    kp_now: Option<f64>,
    kp_days: Vec<KpDay>,
    darkness: f64,
    cloud_cover: Option<f64>,
) -> AuroraReport {
    AuroraReport {
        score: score(probability, kp_now, darkness, cloud_cover),
        probability,
        kp_now,
        kp_days,
        cloud_cover,
    }
}

/// Fetch the current OVATION grid and Kp forecast and evaluate them at the
/// place. Both raw documents are shared for 30 minutes per process.
pub fn fetch(
    lat: f64,
    lon: f64,
    cloud_cover: Option<f64>,
    now: DateTime<Utc>,
) -> ApiResult<AuroraReport> {
    // The 923 KB OVATION grid is zero at low latitudes: no tile can appear there.
    if lat.abs() < MIN_LAT {
        return Ok(build_report(None, None, Vec::new(), 0.0, cloud_cover));
    }
    let ovation_bytes = crate::provider::cached_get_bytes(OVATION_URL, &[], BODY_LIMIT, CACHE_TTL)?;
    let kp_bytes = crate::provider::cached_get_bytes(KP_URL, &[], BODY_LIMIT, CACHE_TTL)?;
    let ovation: Ovation = serde_json::from_slice(&ovation_bytes)
        .map_err(|e| format!("parse failed: {e}"))?;
    let kp_raw: Vec<KpRaw> =
        serde_json::from_slice(&kp_bytes).map_err(|e| format!("parse failed: {e}"))?;
    if ovation.coordinates.is_empty() {
        return Err("OVATION grid is empty".to_string());
    }
    let probability = nearest_probability(&ovation.coordinates, lat, lon);
    let (kp_now, kp_days) = parse_kp(&kp_raw, now, lat, lon);
    let dark = darkness(lat, lon, now);
    Ok(build_report(probability, kp_now, kp_days, dark, cloud_cover))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn score_matrix_covers_probability_kp_darkness_and_clouds() {
        // Clear astronomical night: probability maps straight to percent.
        assert_eq!(score(Some(50.0), Some(4.0), 1.0, Some(0.0)), 50);
        // Full cloud cover keeps a quarter.
        assert_eq!(score(Some(50.0), None, 1.0, Some(100.0)), 13);
        // Daylight or missing activity yields zero.
        assert_eq!(score(Some(50.0), None, 0.0, None), 0);
        assert_eq!(score(None, None, 1.0, None), 0);
        // OVATION 0 stays 0 even if Kp is high: local probability wins.
        assert_eq!(score(Some(0.0), Some(9.0), 1.0, None), 0);
        // Without a grid value Kp is the fallback: 2 -> 0, 5 -> 43, 9 -> 100.
        assert_eq!(score(None, Some(2.0), 1.0, None), 0);
        assert_eq!(score(None, Some(5.0), 1.0, None), 43);
        assert_eq!(score(None, Some(9.0), 1.0, None), 100);
        // Twilight and missing cloud cover scale transparently.
        assert_eq!(score(Some(80.0), None, 0.6, None), 48);
        assert_eq!(score(Some(80.0), None, 0.25, Some(50.0)), 13);
    }

    #[test]
    fn darkness_knows_polar_day_and_night() {
        let now = |s: &str| DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc);
        // Tromsø: midnight sun in June (0) and polar night in December (1).
        assert_eq!(darkness(69.65, 18.96, now("2026-06-21T23:00:00Z")), 0.0);
        assert_eq!(darkness(69.65, 18.96, now("2026-12-21T22:00:00Z")), 1.0);
        // Berlin: midnight in winter is night; noon in summer is day.
        assert_eq!(darkness(52.52, 13.4, now("2026-12-15T23:00:00Z")), 1.0);
        assert_eq!(darkness(52.52, 13.4, now("2026-06-21T10:00:00Z")), 0.0);
    }

    #[test]
    fn ovation_picks_the_nearest_grid_point_with_wraparound() {
        let ov: Ovation = serde_json::from_str(include_str!(
            "../../../tests/fixtures/ovation_aurora.json"
        ))
        .unwrap();
        assert_eq!(nearest_probability(&ov.coordinates, 60.1, 10.2), Some(40.0));
        // The 359° cell is selected exactly at the dateline edge of the grid.
        assert_eq!(nearest_probability(&ov.coordinates, 60.0, 359.0), Some(35.0));
        assert_eq!(nearest_probability(&ov.coordinates, 52.5, 13.0), Some(22.0));
        assert_eq!(nearest_probability(&ov.coordinates, 40.0, 10.0), Some(0.0));
        assert_eq!(nearest_probability(&[], 60.0, 10.0), None);
    }

    #[test]
    fn kp_parser_reads_current_slot_and_three_day_maxima() {
        let raw: Vec<KpRaw> = serde_json::from_str(include_str!(
            "../../../tests/fixtures/aurora_kp.json"
        ))
        .unwrap();
        let now = DateTime::parse_from_rfc3339("2026-12-15T16:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let (kp_now, days) = parse_kp(&raw, now, 48.2, 16.37);
        // 15:00 slot (2.33) is the current observed/estimated 3-hour value.
        assert_eq!(kp_now, Some(2.33));
        assert_eq!(days.len(), 3);
        assert_eq!(days[0].date, "2026-12-15");
        assert_eq!(days[1].date, "2026-12-16");
        assert_eq!(days[2].date, "2026-12-17");
        assert!(days.iter().all(|d| d.max_kp >= 2.0 && d.max_kp <= 9.0));
        // Late CET is already the next local day: the UTC date must not win.
        let late = DateTime::parse_from_rfc3339("2026-12-15T23:30:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let (_, late_days) = parse_kp(&raw, late, 48.2, 16.37);
        assert_eq!(late_days[0].date, "2026-12-16");
        // Southern-hemisphere Open-Meteo fallback (Hobart, UTC+10): 14:30 UTC
        // is already 00:30 of the next local day, so the UTC date must not lead.
        let south = DateTime::parse_from_rfc3339("2026-12-15T14:30:00Z")
            .unwrap()
            .with_timezone(&Utc);
        assert_eq!(crate::provider::resolve(-42.88, 147.33), crate::provider::ProviderId::OpenMeteo);
        let (_, south_days) = parse_kp(&raw, south, -42.88, 147.33);
        assert_eq!(south_days[0].date, "2026-12-16");
        // A list that only starts in the future has no current Kp.
        let future_only: Vec<KpRaw> = serde_json::from_str(
            r#"[{"time_tag":"2026-12-20T00:00:00Z","kp":5.0},{"time_tag":"2026-12-20T03:00:00Z","kp":6.0}]"#,
        )
        .unwrap();
        let (future_kp, _) = parse_kp(&future_only, now, 48.2, 16.37);
        assert_eq!(future_kp, None);
        // A feed that stopped hours ago must not present its last slot as "now".
        let stale_now = DateTime::parse_from_rfc3339("2026-12-20T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let (stale_kp, _) = parse_kp(&raw, stale_now, 48.2, 16.37);
        assert_eq!(stale_kp, None);
        // A report built from parsed values is contextual when relevant.
        let report = build_report(Some(40.0), kp_now, days, 1.0, Some(0.0));
        assert_eq!(report.score, 40);
        assert!(report.relevant());
        assert!(!build_report(Some(5.0), None, vec![], 1.0, None).relevant());
    }

    #[test]
    fn low_latitudes_skip_the_network() {
        let report = fetch(1.35, 103.82, Some(50.0), Utc::now()).expect("no-network report");
        assert_eq!(report.score, 0);
        assert!(report.probability.is_none());
        assert!(report.kp_days.is_empty());
        assert!(!report.relevant());
    }

    #[test]
    #[ignore = "network: live NOAA SWPC aurora endpoints"]
    fn live_aurora_endpoints() {
        let now = Utc::now();
        let report = fetch(69.65, 18.96, Some(20.0), now).expect("live aurora");
        assert!(report.score <= 100);
        assert!(report.probability.is_some());
        assert!(report.kp_now.is_some());
        assert!(!report.kp_days.is_empty());
    }
}
