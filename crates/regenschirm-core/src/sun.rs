//! Local sunrise, sunset, civil twilight and moon data.
//!
//! Solar times and the moon phase are computed from the date and coordinates
//! with the NOAA solar formulas and the mean synodic month, so sun and moon
//! tiles work offline and need no third-party service.

use crate::api::{self, ApiResult};
use chrono::{DateTime, Datelike, Duration, FixedOffset, NaiveDate, Utc};
use serde::{Deserialize, Serialize};

/// Offline sun and moon summary for today at the place; the local date comes
/// from the place's UTC offset.
pub fn fetch(lat: f64, lon: f64) -> ApiResult<SunResponse> {
    fetch_at(lat, lon, Utc::now())
}

fn fetch_at(lat: f64, lon: f64, now: DateTime<Utc>) -> ApiResult<SunResponse> {
    if !lat.is_finite() || !lon.is_finite() || !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
        return Err("invalid coordinates".to_string());
    }
    let offset = crate::provider::place_offset(lat, lon, now);
    let date = now.with_timezone(&offset).date_naive();
    Ok(compute(lat, lon, date, offset))
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SunResponse {
    #[serde(default)] pub sunrise: Option<String>,
    #[serde(default)] pub sunset: Option<String>,
    #[serde(default)] pub day_length: Option<u64>,
    #[serde(default)] pub civil_twilight_begin: Option<String>,
    #[serde(default)] pub civil_twilight_end: Option<String>,
    #[serde(default)] pub moon_phase: Option<String>,
    #[serde(default)] pub moon_illumination: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum SolarDay {
    /// Sunrise and sunset as minutes relative to 00:00 UTC of `date`.
    Normal { sunrise: f64, sunset: f64 },
    /// Midnight sun: the sun stays above the horizon all day.
    PolarDay,
    /// Polar night: the sun stays below the horizon all day.
    PolarNight,
}

fn julian_day_at(date: NaiveDate, minutes_utc: f64) -> f64 {
    let y = if date.month() <= 2 { date.year() - 1 } else { date.year() };
    let m = if date.month() <= 2 { date.month() as i32 + 12 } else { date.month() as i32 };
    let a = y.div_euclid(100);
    let b = 2 - a + a.div_euclid(4);
    let jd0 = (365.25 * (y as f64 + 4716.0)).floor()
        + (30.6001 * (m as f64 + 1.0)).floor()
        + date.day() as f64
        + b as f64
        - 1524.5;
    jd0 + minutes_utc / 1440.0
}

/// Equation of time (minutes) and solar declination (radians) for a Julian day.
fn solar_parameters(jd: f64) -> (f64, f64) {
    let t = (jd - 2451545.0) / 36525.0;
    let l0 = (280.46646 + t * (36000.76983 + t * 0.0003032)).rem_euclid(360.0);
    let m = 357.52911 + t * (35999.05029 - 0.0001537 * t);
    let e = 0.016708634 - t * (0.000042037 + 0.0000001267 * t);
    let m_rad = m.to_radians();
    let c = m_rad.sin() * (1.914602 - t * (0.004817 + 0.000014 * t))
        + (2.0 * m_rad).sin() * (0.019993 - 0.000101 * t)
        + (3.0 * m_rad).sin() * 0.000289;
    let omega = 125.04 - 1934.136 * t;
    let app_long = l0 + c - 0.00569 - 0.00478 * omega.to_radians().sin();
    let mean_obliq = 23.0 + (26.0 + (21.448 - t * (46.815 + t * (0.00059 - t * 0.001813))) / 60.0) / 60.0;
    let obliq = mean_obliq + 0.00256 * omega.to_radians().cos();
    let decl = (obliq.to_radians().sin() * app_long.to_radians().sin()).asin();
    let y = (obliq.to_radians() / 2.0).tan().powi(2);
    let l0_rad = l0.to_radians();
    let eqtime = 4.0
        * (y * (2.0 * l0_rad).sin()
            - 2.0 * e * m_rad.sin()
            + 4.0 * e * y * m_rad.sin() * (2.0 * l0_rad).cos()
            - 0.5 * y * y * (4.0 * l0_rad).sin()
            - 1.25 * e * e * (2.0 * m_rad).sin())
        .to_degrees();
    (eqtime, decl)
}

fn solar_day(lat: f64, lon: f64, date: NaiveDate, zenith_deg: f64) -> SolarDay {
    let lat_rad = lat.to_radians();
    let zenith = zenith_deg.to_radians();
    // Refine solar noon three times: equation of time and declination depend
    // slightly on the time of day, so the longitude-only guess is corrected.
    let mut noon_min = 720.0 - 4.0 * lon;
    for iteration in 0..3 {
        let (eqtime, decl) = solar_parameters(julian_day_at(date, noon_min));
        noon_min = 720.0 - 4.0 * lon - eqtime;
        let denom = lat_rad.cos() * decl.cos();
        if denom.abs() < 1e-12 {
            return if lat_rad.sin() * decl.sin() >= zenith.cos() {
                SolarDay::PolarDay
            } else {
                SolarDay::PolarNight
            };
        }
        let cos_ha = zenith.cos() / denom - lat_rad.tan() * decl.tan();
        if !cos_ha.is_finite() || cos_ha >= 1.0 {
            return SolarDay::PolarNight;
        }
        if cos_ha <= -1.0 {
            return SolarDay::PolarDay;
        }
        let ha = cos_ha.acos().to_degrees();
        let sunrise = noon_min - 4.0 * ha;
        let sunset = noon_min + 4.0 * ha;
        if iteration == 2 {
            return SolarDay::Normal { sunrise, sunset };
        }
    }
    SolarDay::PolarNight
}

/// Format minutes UTC since `date` 00:00 as RFC 3339 in `offset`.
fn stamp_minutes(date: NaiveDate, minutes_utc: f64, offset: FixedOffset) -> Option<String> {
    let midnight = date.and_hms_opt(0, 0, 0)?.and_utc();
    let utc = midnight + Duration::seconds((minutes_utc * 60.0).round() as i64);
    Some(utc.with_timezone(&offset).to_rfc3339())
}

const SYNODIC_MONTH_DAYS: f64 = 29.530588853;
/// Reference new moon: 2000-01-06 18:14 UTC (Unix seconds).
const REF_NEW_MOON_EPOCH: i64 = 947_182_440;
const MOON_PHASES: [&str; 8] = [
    "New Moon",
    "Waxing Crescent",
    "First Quarter",
    "Waxing Gibbous",
    "Full Moon",
    "Waning Gibbous",
    "Last Quarter",
    "Waning Crescent",
];

/// Mean-phase moon lookup: phase name and illuminated percentage at `when`.
fn moon_at(when: DateTime<Utc>) -> (String, f64) {
    let reference = DateTime::<Utc>::from_timestamp(REF_NEW_MOON_EPOCH, 0)
        .expect("valid reference new moon timestamp");
    let days = (when - reference).num_seconds() as f64 / 86400.0;
    let phase = days.rem_euclid(SYNODIC_MONTH_DAYS) / SYNODIC_MONTH_DAYS;
    let index = ((phase * 8.0).round() as i64).rem_euclid(8) as usize;
    let illumination = (1.0 - (2.0 * std::f64::consts::PI * phase).cos()) * 50.0;
    (MOON_PHASES[index].to_string(), illumination.clamp(0.0, 100.0))
}

/// Offline sun and moon summary for one local calendar date.
pub fn compute(lat: f64, lon: f64, date: NaiveDate, offset: FixedOffset) -> SunResponse {
    let local_noon_utc = date.and_hms_opt(12, 0, 0).expect("noon").and_utc()
        - Duration::seconds(offset.local_minus_utc() as i64);
    let (moon_phase, moon_illumination) = moon_at(local_noon_utc);

    // 90.833° includes atmospheric refraction and the sun's radius; 96° is
    // civil twilight (sun centre 6° below the horizon).
    let main = solar_day(lat, lon, date, 90.833);
    let civil = match solar_day(lat, lon, date, 96.0) {
        SolarDay::Normal { sunrise, sunset } => (
            stamp_minutes(date, sunrise, offset),
            stamp_minutes(date, sunset, offset),
        ),
        // Midnight sun has no civil twilight boundary; polar night may still
        // have a civil twilight window, handled by the Normal branch above.
        SolarDay::PolarDay | SolarDay::PolarNight => (None, None),
    };
    let (sunrise, sunset, day_length) = match main {
        SolarDay::Normal { sunrise, sunset } => (
            stamp_minutes(date, sunrise, offset),
            stamp_minutes(date, sunset, offset),
            Some(((sunset - sunrise) * 60.0).round().max(0.0) as u64),
        ),
        SolarDay::PolarDay => (None, None, Some(86_400)),
        SolarDay::PolarNight => (None, None, Some(0)),
    };
    SunResponse {
        sunrise,
        sunset,
        day_length,
        civil_twilight_begin: civil.0,
        civil_twilight_end: civil.1,
        moon_phase: Some(moon_phase),
        moon_illumination: Some((moon_illumination * 10.0).round() / 10.0),
    }
}

/// Message id for an API moon phase name.
pub fn moon_phase_key(name: &str) -> &'static str {
    match name {
        "New Moon" => "New moon",
        "Waxing Crescent" => "Waxing crescent",
        "First Quarter" => "First quarter",
        "Waxing Gibbous" => "Waxing gibbous",
        "Full Moon" => "Full moon",
        "Waning Gibbous" => "Waning gibbous",
        "Last Quarter" => "Last quarter",
        "Waning Crescent" => "Waning crescent",
        _ => "Unknown",
    }
}

/// Whether the lit side grows (right) for a waxing phase.
pub fn is_waxing(name: &str) -> bool {
    matches!(name, "Waxing Crescent" | "First Quarter" | "Waxing Gibbous")
}

/// True between sunrise and sunset; uses the polar day/night marker when
/// no sunrise/sunset exists and defaults to daytime when all data is missing.
pub fn is_daytime(resp: &SunResponse, now: DateTime<Utc>) -> bool {
    let sunrise = resp.sunrise.as_deref().and_then(api::parse_ts);
    let sunset = resp.sunset.as_deref().and_then(api::parse_ts);
    match (sunrise, sunset) {
        (Some(sr), Some(ss)) => {
            let sr = sr.with_timezone(&Utc);
            let ss = ss.with_timezone(&Utc);
            sr <= now && now <= ss
        }
        (None, None) => match resp.day_length {
            Some(0) => false,
            Some(86_400) => true,
            _ => true,
        },
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offset(hours: i32) -> FixedOffset {
        FixedOffset::east_opt(hours * 3600).unwrap()
    }

    fn parse(ts: &str) -> DateTime<FixedOffset> {
        DateTime::parse_from_rfc3339(ts).unwrap()
    }

    fn assert_within_minutes(
        got: &str,
        expected: &str,
        tolerance: i64,
    ) {
        let got = parse(got);
        let expected = parse(expected);
        let diff = (got - expected).num_seconds().abs();
        assert!(diff <= tolerance * 60, "{got} vs {expected} (diff {diff}s)");
    }

    #[test]
    fn parse_fixture_stays_compatible() {
        let r: SunResponse = serde_json::from_str(include_str!("../../../tests/fixtures/sun.json")).unwrap();
        assert!(r.sunrise.as_deref().unwrap().contains('T'));
        assert!(r.sunset.is_some());
        assert!(r.moon_phase.is_some());
        assert!(r.moon_illumination.unwrap() > 0.0);
    }

    #[test]
    fn phase_names() {
        assert_eq!(moon_phase_key("Full Moon"), "Full moon");
        assert_eq!(moon_phase_key("Waning Crescent"), "Waning crescent");
        assert_eq!(moon_phase_key("strange"), "Unknown");
        assert!(is_waxing("Waxing Gibbous"));
        assert!(!is_waxing("Waning Gibbous"));
    }

    #[test]
    fn daytime_between_sunrise_and_sunset() {
        let resp = SunResponse {
            sunrise: Some("2026-06-21T05:00:00+02:00".into()),
            sunset: Some("2026-06-21T21:30:00+02:00".into()),
            day_length: None,
            civil_twilight_begin: None,
            civil_twilight_end: None,
            moon_phase: None,
            moon_illumination: None,
        };
        let noon = chrono::DateTime::parse_from_rfc3339("2026-06-21T12:00:00+02:00")
            .unwrap()
            .with_timezone(&Utc);
        let night = chrono::DateTime::parse_from_rfc3339("2026-06-21T23:00:00+02:00")
            .unwrap()
            .with_timezone(&Utc);
        assert!(is_daytime(&resp, noon));
        assert!(!is_daytime(&resp, night));
        let empty = SunResponse {
            sunrise: None,
            sunset: None,
            day_length: None,
            civil_twilight_begin: None,
            civil_twilight_end: None,
            moon_phase: None,
            moon_illumination: None,
        };
        assert!(is_daytime(&empty, night));
        // Polar markers carry day/night without sunrise or sunset strings.
        let polar_night = SunResponse { day_length: Some(0), ..empty.clone() };
        let polar_day = SunResponse { day_length: Some(86_400), ..empty };
        assert!(!is_daytime(&polar_night, noon));
        assert!(is_daytime(&polar_day, night));
    }

    #[test]
    fn berlin_matches_reference_on_winter_date() {
        let date = NaiveDate::from_ymd_opt(2026, 11, 23).unwrap();
        let got = compute(52.52, 13.405, date, offset(1));
        let expected: SunResponse =
            serde_json::from_str(include_str!("../../../tests/fixtures/sun.json")).unwrap();
        assert_within_minutes(got.sunrise.as_deref().unwrap(), expected.sunrise.as_deref().unwrap(), 3);
        assert_within_minutes(got.sunset.as_deref().unwrap(), expected.sunset.as_deref().unwrap(), 3);
        assert_within_minutes(
            got.civil_twilight_begin.as_deref().unwrap(),
            expected.civil_twilight_begin.as_deref().unwrap(),
            3,
        );
        assert_within_minutes(
            got.civil_twilight_end.as_deref().unwrap(),
            expected.civil_twilight_end.as_deref().unwrap(),
            3,
        );
        let expected_len = expected.day_length.unwrap() as i64;
        let got_len = got.day_length.unwrap() as i64;
        assert!((got_len - expected_len).abs() <= 180, "{got_len} vs {expected_len}");
        assert_eq!(got.moon_phase.as_deref(), Some("Full Moon"));
        let moon_diff = (got.moon_illumination.unwrap() - expected.moon_illumination.unwrap()).abs();
        assert!(moon_diff <= 2.0, "moon illumination diff {moon_diff}");
    }

    #[test]
    fn berlin_summer_and_equator_times_are_plausible() {
        let summer = compute(
            52.52,
            13.405,
            NaiveDate::from_ymd_opt(2026, 6, 21).unwrap(),
            offset(2),
        );
        assert_within_minutes(summer.sunrise.as_deref().unwrap(), "2026-06-21T04:43:00+02:00", 3);
        assert_within_minutes(summer.sunset.as_deref().unwrap(), "2026-06-21T21:33:00+02:00", 3);
        assert!(summer.day_length.unwrap() > 16 * 3600);

        let equator = compute(
            0.0,
            0.0,
            NaiveDate::from_ymd_opt(2026, 3, 20).unwrap(),
            offset(0),
        );
        let rise = parse(equator.sunrise.as_deref().unwrap()).time();
        let set = parse(equator.sunset.as_deref().unwrap()).time();
        assert!(rise >= chrono::NaiveTime::from_hms_opt(5, 50, 0).unwrap());
        assert!(rise <= chrono::NaiveTime::from_hms_opt(6, 20, 0).unwrap());
        assert!(set >= chrono::NaiveTime::from_hms_opt(17, 50, 0).unwrap());
        assert!(set <= chrono::NaiveTime::from_hms_opt(18, 20, 0).unwrap());
        let len = equator.day_length.unwrap();
        assert!((len as i64 - 12 * 3600).abs() <= 10 * 60, "equator day length {len}");
    }

    #[test]
    fn polar_day_and_night_are_marked() {
        let summer = compute(
            69.6492,
            18.9553,
            NaiveDate::from_ymd_opt(2026, 6, 21).unwrap(),
            offset(2),
        );
        assert!(summer.sunrise.is_none() && summer.sunset.is_none());
        assert_eq!(summer.day_length, Some(86_400));
        assert!(summer.civil_twilight_begin.is_none() && summer.civil_twilight_end.is_none());

        let winter = compute(
            69.6492,
            18.9553,
            NaiveDate::from_ymd_opt(2026, 12, 21).unwrap(),
            offset(1),
        );
        assert!(winter.sunrise.is_none() && winter.sunset.is_none());
        assert_eq!(winter.day_length, Some(0));
    }

    #[test]
    fn moon_reference_dates_are_within_tolerance() {
        let reference = DateTime::<Utc>::from_timestamp(REF_NEW_MOON_EPOCH, 0).unwrap();
        let (phase, illumination) = moon_at(reference);
        assert_eq!(phase, "New Moon");
        assert!(illumination <= 0.5, "new moon illumination {illumination}");

        let full = reference + Duration::seconds((SYNODIC_MONTH_DAYS * 0.5 * 86400.0) as i64);
        let (phase, illumination) = moon_at(full);
        assert_eq!(phase, "Full Moon");
        assert!(illumination >= 99.5, "full moon illumination {illumination}");

        let first_quarter = reference + Duration::seconds((SYNODIC_MONTH_DAYS * 0.25 * 86400.0) as i64);
        let (phase, illumination) = moon_at(first_quarter);
        assert_eq!(phase, "First Quarter");
        assert!((illumination - 50.0).abs() <= 1.0, "quarter illumination {illumination}");
    }

    #[test]
    fn fetch_is_local_and_validates_coordinates() {
        let sun = fetch(52.52, 13.405).expect("local sun");
        assert!(sun.sunrise.is_some() && sun.sunset.is_some());
        assert!(sun.moon_phase.is_some());
        assert!(fetch(91.0, 0.0).is_err());
        assert!(fetch(0.0, 181.0).is_err());
    }

    #[test]
    fn fetch_uses_place_timezone_and_polar_night() {
        let summer = parse("2026-06-21T12:00:00Z").with_timezone(&Utc);
        let berlin = fetch_at(52.52, 13.405, summer).unwrap();
        let sunrise = parse(berlin.sunrise.as_deref().unwrap());
        assert_eq!(sunrise.offset().local_minus_utc(), 7200);
        assert_within_minutes(
            berlin.sunrise.as_deref().unwrap(),
            "2026-06-21T04:43:00+02:00",
            3,
        );
        let winter = parse("2026-12-21T12:00:00Z").with_timezone(&Utc);
        let paris = fetch_at(48.8566, 2.3522, winter).unwrap();
        assert!(
            paris.sunrise.as_deref().unwrap().ends_with("+01:00"),
            "{:?}",
            paris.sunrise
        );
        // The exact North Pole is polar night in December, not 24 h daylight.
        let pole = compute(
            90.0,
            0.0,
            NaiveDate::from_ymd_opt(2026, 12, 21).unwrap(),
            offset(0),
        );
        assert!(pole.sunrise.is_none() && pole.sunset.is_none());
        assert_eq!(pole.day_length, Some(0));
    }
}
