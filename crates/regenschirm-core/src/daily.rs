//! Daily aggregates from hourly records, plus the provider-daily path used
//! when a provider supplies ready-made daily rows.
//!
//! Days group by the local date encoded in each timestamp's UTC offset.
//! Missing precipitation and probability values stay distinct from measured
//! zero via the `*_known` flags so the UI can show a placeholder instead of a
//! fake 0. Periods cover morning (6–11), afternoon (12–17) and evening (18–23).

use crate::api::{self, WeatherRecord};
use chrono::Timelike;
use std::collections::BTreeMap;

/// Precipitation type ordered from rain to hail, so `max` merges toward the
/// most frozen kind present in a period.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PrecipKind {
    Rain,
    Sleet,
    Snow,
    Hail,
}

impl PrecipKind {
    pub fn from_record(condition: Option<&str>, icon: Option<&str>) -> Self {
        match condition.or(icon).unwrap_or("") {
            "hail" => Self::Hail,
            "snow" => Self::Snow,
            "sleet" => Self::Sleet,
            _ => Self::Rain,
        }
    }

    pub fn label(self) -> String {
        match self {
            Self::Rain => crate::i18n::tr("Rain"),
            Self::Sleet => crate::i18n::tr("Sleet"),
            Self::Snow => crate::i18n::tr("Snow"),
            Self::Hail => crate::i18n::tr("Hail"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct DayPeriod {
    pub temp_max: Option<f64>,
    pub precip_sum: f64,
    /// False when no hourly record carried a precipitation amount (e.g. ECCC
    /// Citypage); the UI shows a placeholder instead of a fake 0 mm.
    pub precip_known: bool,
    pub precip_kind: Option<PrecipKind>,
    pub icon: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Day {
    pub date: chrono::NaiveDate,
    pub tmin: Option<f64>,
    pub tmax: Option<f64>,
    pub precip_sum: f64,
    /// False when the provider publishes no precipitation amounts.
    pub precip_known: bool,
    pub prob_max: f64,
    /// False when no hourly record carried a precipitation probability.
    pub prob_known: bool,
    pub icon: Option<String>,
    pub wind_max: Option<f64>,
    pub gust_max: Option<f64>,
    /// Sum of the hourly sunshine minutes; `None` when the station has no sensor.
    pub sunshine_min: Option<f64>,
    /// morning (6-11), afternoon (12-17), evening (18-23)
    pub periods: [Option<DayPeriod>; 3],
    /// Native 10 % / 90 % precipitation quantiles when the provider supplies
    /// them (MeteoSwiss local forecast).
    pub precip_q10: Option<f64>,
    pub precip_q90: Option<f64>,
}

struct Accum {
    tmin: Option<f64>,
    tmax: Option<f64>,
    precip_sum: f64,
    precip_known: bool,
    prob_max: f64,
    prob_known: bool,
    icon: Option<String>,
    icon_dist: i32,
    wind_max: Option<f64>,
    gust_max: Option<f64>,
    sunshine_min: Option<f64>,
    period_tmax: [Option<f64>; 3],
    period_precip: [f64; 3],
    period_precip_known: [bool; 3],
    period_precip_kind: [Option<PrecipKind>; 3],
    period_icon: [Option<String>; 3],
    period_icon_dist: [i32; 3],
}

impl Default for Accum {
    fn default() -> Self {
        Self {
            tmin: None,
            tmax: None,
            precip_sum: 0.0,
            precip_known: false,
            prob_max: 0.0,
            prob_known: false,
            icon: None,
            icon_dist: i32::MAX,
            wind_max: None,
            gust_max: None,
            sunshine_min: None,
            period_tmax: [None; 3],
            period_precip: [0.0; 3],
            period_precip_known: [false; 3],
            period_precip_kind: [None; 3],
            period_icon: [None, None, None],
            period_icon_dist: [i32::MAX; 3],
        }
    }
}

fn merge_precip_kind(cur: Option<PrecipKind>, r: &WeatherRecord) -> Option<PrecipKind> {
    if r.precipitation.unwrap_or(0.0) <= 0.0 {
        return cur;
    }
    let next = PrecipKind::from_record(r.condition.as_deref(), r.icon.as_deref());
    Some(cur.map_or(next, |prev| prev.max(next)))
}

/// Group hourly records by local date and summarise each day.
pub fn aggregate(records: &[WeatherRecord]) -> Vec<Day> {
    let mut map: BTreeMap<chrono::NaiveDate, Accum> = BTreeMap::new();
    for r in records {
        let Some(ts) = api::parse_ts(&r.timestamp) else { continue };
        let e = map.entry(ts.date_naive()).or_default();
        if let Some(t) = r.temperature {
            e.tmin = Some(e.tmin.map_or(t, |v: f64| v.min(t)));
            e.tmax = Some(e.tmax.map_or(t, |v: f64| v.max(t)));
        }
        if let Some(p) = r.precipitation { e.precip_sum += p; e.precip_known = true; }
        if let Some(p) = r.precipitation_probability {
            e.prob_max = e.prob_max.max(p);
            e.prob_known = true;
        }
        if let Some(w) = r.wind_speed { e.wind_max = Some(e.wind_max.map_or(w, |v| v.max(w))); }
        if let Some(g) = r.wind_gust_speed { e.gust_max = Some(e.gust_max.map_or(g, |v| v.max(g))); }
        if let Some(s) = r.sunshine.filter(|v| v.is_finite() && *v >= 0.0) {
            e.sunshine_min = Some(e.sunshine_min.unwrap_or(0.0) + s);
        }
        // Pick the icon closest to local noon so a missing icon at 12:00 does
        // not leave the day without one.
        let dist = (ts.hour() as i32 - 12).abs();
        if r.icon.is_some() && dist < e.icon_dist { e.icon_dist = dist; e.icon = r.icon.clone(); }

        let period = match ts.hour() {
            6..=11 => Some(0),
            12..=17 => Some(1),
            18..=23 => Some(2),
            _ => None,
        };
        if let Some(pi) = period {
            if let Some(t) = r.temperature {
                e.period_tmax[pi] = Some(e.period_tmax[pi].map_or(t, |v: f64| v.max(t)));
            }
            if let Some(p) = r.precipitation {
                e.period_precip[pi] += p;
                e.period_precip_known[pi] = true;
            }
            e.period_precip_kind[pi] = merge_precip_kind(e.period_precip_kind[pi], r);
            // Period icon comes from the hour closest to 9:00, 15:00 or 21:00.
            let dist = (ts.hour() as i32 - [9, 15, 21][pi]).abs();
            if r.icon.is_some() && dist < e.period_icon_dist[pi] {
                e.period_icon_dist[pi] = dist;
                e.period_icon[pi] = r.icon.clone();
            }
        }
    }
    map.into_iter().map(|(date, e)| {
        let periods = std::array::from_fn(|index| {
            if e.period_tmax[index].is_none()
                && e.period_precip[index] == 0.0
                && e.period_icon[index].is_none()
            {
                None
            } else {
                Some(DayPeriod {
                    temp_max: e.period_tmax[index],
                    precip_sum: e.period_precip[index],
                    precip_known: e.period_precip_known[index],
                    precip_kind: e.period_precip_kind[index],
                    icon: e.period_icon[index].clone(),
                })
            }
        });
        Day {
            date,
            tmin: e.tmin,
            tmax: e.tmax,
            precip_sum: e.precip_sum,
            precip_known: e.precip_known,
            prob_max: e.prob_max,
            prob_known: e.prob_known,
            icon: e.icon,
            wind_max: e.wind_max,
            gust_max: e.gust_max,
            sunshine_min: e.sunshine_min,
            periods,
            precip_q10: None,
            precip_q90: None,
        }
    }).collect()
}

/// Daily rows for a forecast: provider-supplied days when present, otherwise
/// aggregated from the hourly records. Provider rows have no periods,
/// probability or wind maxima, so those fields stay empty.
pub fn days_for(resp: &crate::api::WeatherResponse) -> Vec<Day> {
    if resp.daily.is_empty() {
        return aggregate(&resp.weather);
    }
    resp.daily
        .iter()
        .filter_map(|d| {
            let date = chrono::NaiveDate::parse_from_str(&d.date, "%Y-%m-%d").ok()?;
            Some(Day {
                date,
                tmin: d.tmin,
                tmax: d.tmax,
                precip_sum: d.precipitation.unwrap_or(0.0),
                precip_known: d.precipitation.is_some(),
                prob_max: 0.0,
                prob_known: false,
                icon: d.icon.clone(),
                wind_max: None,
                gust_max: None,
                sunshine_min: d.sunshine_min,
                periods: [None, None, None],
                precip_q10: d.precipitation_q10,
                precip_q90: d.precipitation_q90,
            })
        })
        .collect()
}


#[cfg(test)]
mod tests {
    use super::*;

    fn rec(ts: &str, temp: Option<f64>, precip: Option<f64>, prob: Option<f64>) -> WeatherRecord {
        WeatherRecord {
            timestamp: ts.to_string(), temperature: temp, precipitation: precip,
            precipitation_probability: prob, relative_humidity: None, condition: None,
            icon: None, solar: None, sunshine: None, wind_speed: None, wind_direction: None,
            wind_gust_speed: None,
        }
    }

    #[test]
    fn groups_by_local_date() {
        let records = vec![
            rec("2026-11-23T06:00:00+01:00", Some(1.0), Some(0.2), Some(10.0)),
            rec("2026-11-23T12:00:00+01:00", Some(5.0), Some(0.3), Some(40.0)),
            rec("2026-11-23T23:00:00+01:00", Some(2.0), Some(0.0), Some(20.0)),
            rec("2026-11-24T06:00:00+01:00", Some(-1.0), Some(1.0), Some(80.0)),
        ];
        let days = aggregate(&records);
        assert_eq!(days.len(), 2);
        assert_eq!(days[0].date.to_string(), "2026-11-23");
        assert_eq!(days[0].tmin, Some(1.0));
        assert_eq!(days[0].tmax, Some(5.0));
        assert!((days[0].precip_sum - 0.5).abs() < 1e-9);
        assert!(days[0].precip_known);
        assert_eq!(days[0].prob_max, 40.0);
        assert!(days[0].prob_known);
        assert_eq!(days[1].prob_max, 80.0);

        // No probability field at all: not a measured 0 %.
        let none = aggregate(&[rec("2026-11-25T12:00:00+01:00", Some(4.0), Some(0.0), None)]);
        assert_eq!(none[0].prob_max, 0.0);
        assert!(!none[0].prob_known);
    }

    #[test]
    fn empty_input() {
        assert!(aggregate(&[]).is_empty());
    }

    #[test]
    fn splits_days_into_periods_and_tracks_wind() {
        let mut morning = rec("2026-11-23T08:00:00+01:00", Some(5.0), Some(0.2), None);
        morning.wind_speed = Some(10.0);
        morning.wind_gust_speed = Some(20.0);
        let mut afternoon = rec("2026-11-23T14:00:00+01:00", Some(12.0), None, None);
        afternoon.wind_speed = Some(6.0);
        let evening = rec("2026-11-23T20:00:00+01:00", Some(3.0), Some(0.5), None);

        let days = aggregate(&[morning, afternoon, evening]);
        let day = &days[0];
        assert_eq!(day.wind_max, Some(10.0));
        assert_eq!(day.gust_max, Some(20.0));
        assert_eq!(day.periods[0].as_ref().unwrap().temp_max, Some(5.0));
        assert_eq!(day.periods[1].as_ref().unwrap().temp_max, Some(12.0));
        assert_eq!(day.periods[2].as_ref().unwrap().temp_max, Some(3.0));
        assert!((day.periods[2].as_ref().unwrap().precip_sum - 0.5).abs() < 1e-9);
    }

    #[test]
    fn missing_precipitation_amounts_are_not_fake_zeroes() {
        let records = vec![
            rec("2026-11-23T08:00:00+01:00", Some(5.0), None, Some(60.0)),
            rec("2026-11-23T14:00:00+01:00", Some(9.0), None, Some(60.0)),
        ];
        let days = aggregate(&records);
        assert!(!days[0].precip_known);
        assert_eq!(days[0].precip_sum, 0.0);
        assert!(!days[0].periods[0].as_ref().unwrap().precip_known);
        // An explicit 0.0 amount is data, not missing.
        let known = aggregate(&[
            rec("2026-11-24T08:00:00+01:00", Some(5.0), Some(0.0), None),
            rec("2026-11-24T14:00:00+01:00", Some(9.0), None, None),
        ]);
        assert!(known[0].precip_known);
    }

    #[test]
    fn iconless_noon_record_keeps_an_earlier_icon() {
        let mut morning = rec("2026-11-23T09:00:00+01:00", Some(5.0), None, None);
        morning.icon = Some("rain".into());
        let noon = rec("2026-11-23T12:00:00+01:00", Some(6.0), None, None);
        let days = aggregate(&[morning, noon]);
        assert_eq!(days[0].icon.as_deref(), Some("rain"));
        assert_eq!(days[0].periods[0].as_ref().unwrap().icon.as_deref(), Some("rain"));
    }

    #[test]
    fn tracks_frozen_precipitation_kind() {
        let mut r1 = rec("2026-11-23T08:00:00+01:00", Some(0.0), Some(1.2), None);
        r1.condition = Some("snow".into());
        let mut r2 = rec("2026-11-23T14:00:00+01:00", Some(2.0), Some(0.4), None);
        r2.condition = Some("rain".into());
        let days = aggregate(&[r1, r2]);
        assert_eq!(days[0].periods[0].as_ref().unwrap().precip_kind, Some(PrecipKind::Snow));
        assert_eq!(days[0].periods[1].as_ref().unwrap().precip_kind, Some(PrecipKind::Rain));
    }

    #[test]
    fn sums_sunshine_minutes_but_keeps_missing_sensors_missing() {
        let mut first = rec("2026-11-23T08:00:00+01:00", Some(5.0), None, None);
        first.sunshine = Some(20.0);
        let mut second = rec("2026-11-23T14:00:00+01:00", Some(12.0), None, None);
        second.sunshine = Some(35.0);
        let days = aggregate(&[first, second]);
        assert_eq!(days[0].sunshine_min, Some(55.0));

        let zero = rec("2026-11-24T12:00:00+01:00", Some(3.0), None, None);
        assert_eq!(aggregate(&[zero])[0].sunshine_min, None);
        let mut dark = rec("2026-11-25T12:00:00+01:00", Some(3.0), None, None);
        dark.sunshine = Some(0.0);
        assert_eq!(aggregate(&[dark])[0].sunshine_min, Some(0.0));
    }
}
