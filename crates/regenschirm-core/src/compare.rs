//! Side-by-side comparison of saved places. Reuses the same cache entries as
//! the saved-place preview (`current`) plus the hourly forecast cache
//! (`weather`), fetching missing entries only when asked to.

use crate::api::{self, CurrentResponse, WeatherResponse};
use crate::cache::{Cache, weather_key};
use crate::daily;
use crate::location::SavedLocation;
use crate::ttl;
use chrono::{Duration, NaiveDate, Utc};

#[derive(Debug, Clone, PartialEq)]
pub struct CompareDay {
    pub date: NaiveDate,
    pub tmin: Option<f64>,
    pub tmax: Option<f64>,
    pub icon: Option<String>,
    pub precip_sum: f64,
    pub precip_known: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlaceComparison {
    pub name: String,
    pub lat: f64,
    pub lon: f64,
    pub temperature: Option<f64>,
    pub icon: Option<String>,
    pub condition: Option<String>,
    pub days: Vec<CompareDay>,
}

fn load_or_fetch(
    cache: &Cache,
    place: &SavedLocation,
    tz: &str,
    fetch_stale: bool,
    extend: bool,
    confidence: bool,
    now: chrono::DateTime<Utc>,
) -> (Option<CurrentResponse>, Option<WeatherResponse>) {
    let mut current = cache
        .load::<CurrentResponse>("current", place.lat, place.lon, ttl::CURRENT_TTL_SECS as i64)
        .map(|(v, _)| v);
    let mut weather = cache
        .load::<WeatherResponse>(&weather_key(extend, confidence), place.lat, place.lon, ttl::WEATHER_TTL_SECS as i64)
        .map(|(v, _)| v);
    if fetch_stale && (current.is_none() || weather.is_none()) {
        if current.is_none() {
            current = api::current_weather(place.lat, place.lon, tz).ok();
            if let Some(c) = &current {
                cache.save("current", place.lat, place.lon, c);
            }
        }
        if weather.is_none() {
            // Same local-midnight window and flags as the main forecast fetch,
            // so the shared cache entry stays usable by the dashboard.
            let start = ttl::day_start(now.with_timezone(&chrono::Local));
            let date = start.to_rfc3339();
            let last = (start + Duration::days(10)).to_rfc3339();
            weather = api::weather(cache, place.lat, place.lon, &date, &last, tz, extend, confidence).ok();
            if let Some(w) = &weather {
                cache.save(&weather_key(extend, confidence), place.lat, place.lon, w);
            }
        }
    }
    (current, weather)
}

/// One entry per saved place (same order), with up to five forecast days.
pub fn compare_places(
    cache: &Cache,
    places: &[SavedLocation],
    tz: &str,
    fetch_stale: bool,
    extend: bool,
    confidence: bool,
    now: chrono::DateTime<Utc>,
) -> Vec<PlaceComparison> {
    std::thread::scope(|scope| {
        let handles: Vec<_> = places
            .iter()
            .map(|place| {
                let cache = cache;
                scope.spawn(move || {
                    let (current, weather) =
                        load_or_fetch(cache, place, tz, fetch_stale, extend, confidence, now);
                    let days = weather
                        .as_ref()
                        .map(|w| {
                            daily::days_for(w)
                                .into_iter()
                                .take(5)
                                .map(|d| CompareDay {
                                    date: d.date,
                                    tmin: d.tmin,
                                    tmax: d.tmax,
                                    icon: d.icon,
                                    precip_sum: d.precip_sum,
                                    precip_known: d.precip_known,
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    PlaceComparison {
                        name: place.name.clone(),
                        lat: place.lat,
                        lon: place.lon,
                        temperature: current.as_ref().and_then(|c| c.weather.temperature),
                        icon: current.as_ref().and_then(|c| c.weather.icon.clone()),
                        condition: current.as_ref().and_then(|c| c.weather.condition.clone()),
                        days,
                    }
                })
            })
            .collect();
        handles
            .into_iter()
            .zip(places.iter())
            .map(|(h, place)| h.join().unwrap_or(PlaceComparison {
                name: place.name.clone(),
                lat: place.lat,
                lon: place.lon,
                temperature: None,
                icon: None,
                condition: None,
                days: Vec::new(),
            }))
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{CurrentWeather, WeatherRecord};
    use chrono::DateTime;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "regenschirm-compare-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn current(temp: f64, icon: &str, condition: &str) -> CurrentResponse {
        CurrentResponse {
            weather: CurrentWeather {
                timestamp: "2026-12-15T12:00:00+01:00".into(),
                source_id: None,
                icon: Some(icon.into()),
                condition: Some(condition.into()),
                temperature: Some(temp),
                dew_point: None,
                relative_humidity: None,
                pressure_msl: None,
                visibility: None,
                cloud_cover: None,
                precipitation_60: None,
                sunshine_60: None,
                solar_60: None,
                wind_speed_10: None,
                wind_direction_10: None,
                wind_gust_speed_10: None,
            },
            sources: Vec::new(),
            fallback: false,
        }
    }

    fn multi_day_weather(base_temp: f64) -> WeatherResponse {
        let mut weather = Vec::new();
        for day in 0..6 {
            weather.push(WeatherRecord {
                timestamp: format!("2026-12-{:02}T12:00:00+01:00", 15 + day),
                temperature: Some(base_temp + day as f64),
                precipitation: Some(if day == 0 { 2.0 } else { 0.0 }),
                precipitation_probability: Some(30.0),
                relative_humidity: None,
                condition: Some("dry".into()),
                icon: Some("clear-day".into()),
                solar: None,
                sunshine: None,
                wind_speed: None,
                wind_direction: None,
                wind_gust_speed: None,
            });
        }
        WeatherResponse {
            weather,
            fallback: false,
            days4_10_open_meteo: false,
            daily: Vec::new(),
            hourly_open_meteo: false,
            confidence: Vec::new(),
            confidence_open_meteo: false,
        }
    }

    #[test]
    fn compare_snapshot_reads_preview_cache_and_caps_at_five_days() {
        let dir = scratch("snapshot");
        let cache = Cache::new(dir);
        let places = vec![
            SavedLocation { name: "Berlin".into(), lat: 52.52, lon: 13.405 },
            SavedLocation { name: "Hamburg".into(), lat: 53.55, lon: 9.99 },
        ];
        cache.save("current", 52.52, 13.405, &current(4.5, "cloudy", "dry"));
        cache.save(&weather_key(false, false), 52.52, 13.405, &multi_day_weather(3.0));
        cache.save("current", 53.55, 9.99, &current(6.0, "rain", "rain"));
        // No weather cache for Hamburg, fetch_stale=false keeps it empty.
        let now = DateTime::parse_from_rfc3339("2026-12-15T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let snap = compare_places(&cache, &places, "Europe/Berlin", false, false, false, now);
        assert_eq!(snap.len(), 2);
        assert_eq!(snap[0].name, "Berlin");
        assert_eq!(snap[0].temperature, Some(4.5));
        assert_eq!(snap[0].icon.as_deref(), Some("cloudy"));
        assert_eq!(snap[0].days.len(), 5, "only three to five days are compared");
        assert_eq!(snap[0].days[0].date.to_string(), "2026-12-15");
        assert_eq!(snap[0].days[0].tmin, Some(3.0));
        assert_eq!(snap[0].days[0].tmax, Some(3.0));
        assert_eq!(snap[0].days[0].precip_sum, 2.0);
        assert_eq!(snap[0].days[4].date.to_string(), "2026-12-19");
        assert_eq!(snap[1].name, "Hamburg");
        assert_eq!(snap[1].temperature, Some(6.0));
        assert!(snap[1].days.is_empty());
        let _ = std::fs::remove_dir_all(cache.base_dir());
    }
}
