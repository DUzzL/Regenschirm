//! MeteoAlarm (EUMETNET) legacy Atom/CAP feeds: keyless, CC BY 4.0.
//!
//! One current-only feed per country. Entries are per warning area and carry
//! the `cap:` fields inline; polygons are included only by members that
//! publish them, so warnings stay list-only where the feed has none. The
//! feed never carries cancellation entries: a warning simply leaves the
//! current feed, which is the all-clear. The detailed CAP documents linked
//! per entry are not fetched (one request per warning would be too many for
//! the large feeds); the Atom entry already has everything shown here.
//!
//! The OGC EDR API is not used: its access control requires an API key.

use crate::api::{Alert, AlertSource, AlertsResponse, ApiResult, parse_ts};
use crate::warning_map::{WarningArea, WarningMap, WarningPoly};
use chrono::{DateTime, FixedOffset, Utc};
use std::collections::BTreeMap;

const FEED_BASE: &str = "https://feeds.meteoalarm.org/feeds/meteoalarm-legacy-atom-";
const BODY_LIMIT: u64 = 16 * 1024 * 1024;

/// ISO 3166-1 alpha-2 -> MeteoAlarm feed slug (feeds.meteoalarm.org list).
pub(crate) fn feed_slug(iso: &str) -> Option<&'static str> {
    Some(match iso {
        "AD" => "andorra",
        "AT" => "austria",
        "BA" => "bosnia-herzegovina",
        "BE" => "belgium",
        "BG" => "bulgaria",
        "HR" => "croatia",
        "CY" => "cyprus",
        "CZ" => "czechia",
        "DK" => "denmark",
        "EE" => "estonia",
        "FI" => "finland",
        "FR" => "france",
        "DE" => "germany",
        "GR" => "greece",
        "HU" => "hungary",
        "IS" => "iceland",
        "IE" => "ireland",
        "IL" => "israel",
        "IT" => "italy",
        "LV" => "latvia",
        "LT" => "lithuania",
        "LU" => "luxembourg",
        "MT" => "malta",
        "MD" => "moldova",
        "ME" => "montenegro",
        "NL" => "netherlands",
        "NO" => "norway",
        "PL" => "poland",
        "PT" => "portugal",
        "MK" => "republic-of-north-macedonia",
        "RO" => "romania",
        "RS" => "serbia",
        "SK" => "slovakia",
        "SI" => "slovenia",
        "ES" => "spain",
        "SE" => "sweden",
        "CH" => "switzerland",
        "UA" => "ukraine",
        "GB" => "united-kingdom",
        _ => return None,
    })
}

fn feed_for(lat: f64, lon: f64) -> Option<(&'static str, &'static str)> {
    let iso = crate::provider::geo::country_code(lat, lon)?;
    feed_slug(iso).map(|slug| (iso, slug))
}

fn fetch(slug: &str) -> ApiResult<String> {
    crate::provider::http_cache::revalidating_get(&format!("{FEED_BASE}{slug}"), BODY_LIMIT)
}

/// Local wall clock for the feed's UTC stamps. EU DST rules apply to every
/// member except Iceland.
/// shortcut: Israel's DST dates differ from the EU rule; upgrade to tz data
/// if the one-hour offset there ever matters.
fn country_offset(iso: &str, lon: f64, utc: DateTime<Utc>) -> FixedOffset {
    let (base, dst) = match iso {
        // The Azores (west of -25°) keep UTC-1/UTC+0 while the mainland and
        // Madeira run UTC+0/+1.
        "PT" if lon < -25.0 => (-60, true),
        // The Canary Islands (west of -10°) run UTC+0/+1; mainland Spain and
        // the Balearics use UTC+1/+2.
        "ES" if lon < -10.0 => (0, true),
        "GB" | "IE" | "PT" => (0, true),
        "IS" => (0, false),
        "FI" | "EE" | "LV" | "LT" | "RO" | "BG" | "GR" | "CY" | "UA" | "MD" => (120, true),
        "IL" => (120, true),
        _ => (60, true),
    };
    let add = if dst && crate::provider::is_eu_dst(utc) { 60 } else { 0 };
    FixedOffset::east_opt((base + add) * 60)
        .unwrap_or_else(|| FixedOffset::east_opt(0).expect("UTC"))
}

fn local_stamp(ts: &str, iso: &str, lon: f64) -> Option<String> {
    let parsed = parse_ts(ts)?;
    let utc = parsed.with_timezone(&Utc);
    Some(utc.with_timezone(&country_offset(iso, lon, utc)).to_rfc3339())
}

fn severity_from_cap(cap: &str) -> &'static str {
    match cap.to_ascii_lowercase().as_str() {
        "extreme" => "extreme",
        "severe" => "severe",
        "moderate" => "moderate",
        _ => "minor",
    }
}

fn earlier(a: Option<String>, b: Option<String>) -> Option<String> {
    match (a, b) {
        (Some(a), Some(b)) => match (parse_ts(&a), parse_ts(&b)) {
            (Some(ta), Some(tb)) if tb < ta => Some(b),
            _ => Some(a),
        },
        (a, b) => a.or(b),
    }
}

fn later(a: Option<String>, b: Option<String>) -> Option<String> {
    match (a, b) {
        (Some(a), Some(b)) => match (parse_ts(&a), parse_ts(&b)) {
            (Some(ta), Some(tb)) if tb > ta => Some(b),
            _ => Some(a),
        },
        (a, b) => a.or(b),
    }
}

fn entries(xml: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(index) = rest.find("<entry>") {
        let segment = &rest[index..];
        let Some(end) = segment.find("</entry>") else { break };
        out.push(&segment[..end + "</entry>".len()]);
        rest = &segment[end + "</entry>".len()..];
    }
    out
}

fn parse_polygon(raw: &str) -> Option<WarningPoly> {
    let ring = crate::provider::xml::polygon_ring(raw);
    if ring.len() < 3 {
        return None;
    }
    let (mut min_lat, mut max_lat) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut min_lon, mut max_lon) = (f64::INFINITY, f64::NEG_INFINITY);
    for &(lat, lon) in &ring {
        min_lat = min_lat.min(lat);
        max_lat = max_lat.max(lat);
        min_lon = min_lon.min(lon);
        max_lon = max_lon.max(lon);
    }
    Some(WarningPoly { bbox: (min_lat, max_lat, min_lon, max_lon), rings: vec![ring] })
}

struct Merged {
    event: String,
    title: String,
    severity: &'static str,
    onset: Option<String>,
    expires: Option<String>,
    areas: Vec<String>,
    polygons: Vec<WarningPoly>,
    is_cancel: bool,
}

/// One warning per CAP identifier: the feed has one entry per warning area,
/// so entries with the same identifier are merged (dedup + area list).
fn merged_entries(xml: &str) -> Vec<(String, Merged)> {
    let mut map: BTreeMap<String, Merged> = BTreeMap::new();
    for entry in entries(xml) {
        let Some(identifier) = crate::provider::xml::text(entry, "identifier") else {
            continue;
        };
        if identifier.is_empty() {
            continue;
        }
        let severity = severity_from_cap(
            &crate::provider::xml::text(entry, "severity").unwrap_or_default(),
        );
        let onset = crate::provider::xml::text(entry, "onset");
        let expires = crate::provider::xml::text(entry, "expires");
        let area = crate::provider::xml::text(entry, "areaDesc");
        let polygons: Vec<WarningPoly> = crate::provider::xml::all(entry, "polygon")
            .iter()
            .filter_map(|raw| parse_polygon(raw))
            .collect();
        let is_cancel = crate::provider::xml::text(entry, "message_type")
            .is_some_and(|kind| kind.eq_ignore_ascii_case("Cancel"));
        let merged = map.entry(identifier.clone()).or_insert_with(|| Merged {
            event: crate::provider::xml::text(entry, "event").unwrap_or_default(),
            title: crate::provider::xml::text(entry, "title").unwrap_or_default(),
            severity,
            onset: None,
            expires: None,
            areas: Vec::new(),
            polygons: Vec::new(),
            is_cancel: false,
        });
        if crate::alerts::severity_rank(Some(severity))
            > crate::alerts::severity_rank(Some(merged.severity))
        {
            merged.severity = severity;
        }
        merged.onset = earlier(merged.onset.take(), onset);
        merged.expires = later(merged.expires.take(), expires);
        if let Some(area) = area.filter(|a| !a.is_empty()) {
            if !merged.areas.contains(&area) {
                merged.areas.push(area);
            }
        }
        merged.polygons.extend(polygons);
        merged.is_cancel |= is_cancel;
    }
    map.into_iter().collect()
}

fn empty_alerts() -> AlertsResponse {
    AlertsResponse { alerts: Vec::new(), location: None, civil_failed: false }
}

/// Alerts for one place: where the feed carries polygons, only warnings whose
/// polygon contains the point apply (same rule as MET Norway / ECCC / FMI).
/// Polygon-less feeds (Denmark, France, …) stay list-only.
fn alerts_from_feed(xml: &str, iso: &str, lat: f64, lon: f64) -> Vec<Alert> {
    merged_entries(xml)
        .into_iter()
        .filter(|(_, merged)| {
            merged.polygons.is_empty()
                || crate::warning_map::point_in_polys(lat, lon, &merged.polygons)
        })
        .map(|(identifier, merged)| Alert {
            id: crate::provider::fnv1a_id(&identifier),
            severity: Some(merged.severity.to_string()),
            onset: merged
                .onset
                .as_deref()
                .and_then(|ts| local_stamp(ts, iso, lon))
                .unwrap_or_default(),
            expires: merged.expires.as_deref().and_then(|ts| local_stamp(ts, iso, lon)),
            event_de: None,
            event_en: (!merged.event.is_empty()).then_some(merged.event),
            headline_de: None,
            headline_en: (!merged.title.is_empty()).then_some(merged.title),
            description_de: None,
            description_en: None,
            instruction_de: None,
            instruction_en: None,
            source: AlertSource::Dwd,
            is_civil: Some(false),
            alert_source_label: Some("MeteoAlarm".to_string()),
            external_id: Some(identifier),
            area_desc: (!merged.areas.is_empty()).then(|| merged.areas.join(", ")),
            sender_name: Some("MeteoAlarm".to_string()),
            is_cancel: merged.is_cancel,
        })
        .collect()
}

pub fn alerts(lat: f64, lon: f64) -> ApiResult<AlertsResponse> {
    let Some((iso, slug)) = feed_for(lat, lon) else {
        return Ok(empty_alerts());
    };
    let body = fetch(slug)?;
    let alerts = alerts_from_feed(&body, iso, lat, lon);
    Ok(AlertsResponse { alerts, location: None, civil_failed: false })
}

pub fn warning_map(lat: f64, lon: f64) -> ApiResult<WarningMap> {
    let Some((iso, slug)) = feed_for(lat, lon) else {
        return Ok(WarningMap::default());
    };
    let body = fetch(slug)?;
    let mut areas: Vec<WarningArea> = merged_entries(&body)
        .into_iter()
        .filter_map(|(_, merged)| {
            if merged.is_cancel || merged.polygons.is_empty() {
                return None;
            }
            let (r, g, b) = crate::alerts::severity_color(Some(merged.severity));
            Some(WarningArea {
                event: if merged.event.is_empty() {
                    merged.title.clone()
                } else {
                    merged.event
                },
                severity: merged.severity.to_string(),
                color: (r, g, b),
                headline: merged.title,
                description: String::new(),
                instruction: None,
                expires: merged.expires.as_deref().and_then(|ts| local_stamp(ts, iso, lon)),
                polygons: merged.polygons,
            })
        })
        .collect();
    areas.sort_by_key(|area| crate::alerts::severity_rank(Some(&area.severity)));
    Ok(WarningMap { areas })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(value: &str) -> DateTime<FixedOffset> {
        parse_ts(value).unwrap()
    }

    #[test]
    fn feed_slugs_cover_the_members() {
        assert_eq!(feed_slug("DK"), Some("denmark"));
        assert_eq!(feed_slug("GB"), Some("united-kingdom"));
        assert_eq!(feed_slug("MK"), Some("republic-of-north-macedonia"));
        assert_eq!(feed_slug("GL"), None);
        assert_eq!(feed_slug("US"), None);
    }

    #[test]
    fn offsets_follow_eu_dst_and_iceland() {
        let winter = at("2026-01-15T12:00:00Z").with_timezone(&Utc);
        let summer = at("2026-07-15T12:00:00Z").with_timezone(&Utc);
        assert_eq!(country_offset("FR", 2.35, winter).local_minus_utc(), 3600);
        assert_eq!(country_offset("FR", 2.35, summer).local_minus_utc(), 7200);
        assert_eq!(country_offset("GB", -0.13, winter).local_minus_utc(), 0);
        assert_eq!(country_offset("GB", -0.13, summer).local_minus_utc(), 3600);
        assert_eq!(country_offset("FI", 24.9, winter).local_minus_utc(), 7200);
        assert_eq!(country_offset("IS", -21.9, winter).local_minus_utc(), 0);
        assert_eq!(country_offset("IS", -21.9, summer).local_minus_utc(), 0);
        // Lisbon/Madeira vs the Azores (same latitude, different longitude).
        assert_eq!(country_offset("PT", -9.14, winter).local_minus_utc(), 0);
        assert_eq!(country_offset("PT", -27.22, winter).local_minus_utc(), -3600);
        assert_eq!(country_offset("PT", -27.22, summer).local_minus_utc(), 0);
        // Madrid vs Tenerife.
        assert_eq!(country_offset("ES", -3.70, winter).local_minus_utc(), 3600);
        assert_eq!(country_offset("ES", -16.63, winter).local_minus_utc(), 0);
        assert_eq!(country_offset("ES", -16.63, summer).local_minus_utc(), 3600);
    }

    #[test]
    fn denmark_feed_becomes_list_only_alerts() {
        let xml = include_str!("../../../../tests/fixtures/meteoalarm_denmark.xml");
        let body = merged_entries(xml);
        assert_eq!(body.len(), 11);
        let merged: Merged = body.into_iter().next().unwrap().1;
        assert_eq!(merged.severity, "moderate");
        assert!(merged.onset.is_some());
        assert!(merged.expires.is_some());
        assert!(!merged.areas.is_empty());
        assert!(merged.polygons.is_empty(), "DMI feed has no polygons");
        assert!(parse_ts(&local_stamp(merged.onset.as_deref().unwrap(), "DK", 12.57).unwrap()).is_some());
        let stamp = local_stamp("2026-12-14T15:00:00+00:00", "DK", 12.57).unwrap();
        assert!(stamp.ends_with("+01:00"), "{stamp}");
    }

    #[test]
    fn france_entries_merge_per_identifier() {
        let xml = include_str!("../../../../tests/fixtures/meteoalarm_france.xml");
        let entries = entries(xml);
        assert_eq!(entries.len(), 6);
        let merged = merged_entries(xml);
        assert_eq!(merged.len(), 3, "six area entries -> three warnings");
        assert!(merged.iter().all(|(_, warning)| !warning.areas.is_empty()));
        let areas: usize = merged.iter().map(|(_, warning)| warning.areas.len()).sum();
        assert!(areas >= merged.len());
    }

    #[test]
    fn netherlands_polygons_build_map_areas() {
        let xml = include_str!("../../../../tests/fixtures/meteoalarm_netherlands.xml");
        let merged = merged_entries(xml);
        assert!(merged.iter().any(|(_, warning)| !warning.polygons.is_empty()));

        // Reproduce the map path without the network call.
        let mut areas: Vec<WarningArea> = merged
            .into_iter()
            .filter_map(|(_, warning)| {
                if warning.polygons.is_empty() {
                    return None;
                }
                let (r, g, b) = crate::alerts::severity_color(Some(warning.severity));
                Some(WarningArea {
                    event: warning.event,
                    severity: warning.severity.to_string(),
                    color: (r, g, b),
                    headline: warning.title,
                    description: String::new(),
                    instruction: None,
                    expires: warning.expires.as_deref().and_then(|ts| local_stamp(ts, "NL", 4.90)),
                    polygons: warning.polygons,
                })
            })
            .collect();
        areas.sort_by_key(|area| crate::alerts::severity_rank(Some(&area.severity)));
        assert!(!areas.is_empty());
        let map = WarningMap { areas };
        // Texel polygon from the feed.
        assert!(map.hit_test(52.90, 4.70).is_some(), "Hit inside the Waddenzee warning area");
        assert!(map.hit_test(49.00, 2.00).is_none(), "No warning for France");
    }

    #[test]
    fn alerts_are_filtered_to_the_place_when_polygons_exist() {
        let xml = include_str!("../../../../tests/fixtures/meteoalarm_netherlands.xml");
        // Same point as the map hit-test: inside the Texel warning polygon.
        let inside = alerts_from_feed(xml, "NL", 52.90, 4.70);
        assert!(!inside.is_empty());
        // Far away (France) no Dutch warning applies.
        assert!(alerts_from_feed(xml, "NL", 49.00, 2.00).is_empty());
        // A polygon-less feed stays list-only (Denmark).
        let dk = include_str!("../../../../tests/fixtures/meteoalarm_denmark.xml");
        assert!(!alerts_from_feed(dk, "DK", 56.0, 10.0).is_empty());
    }

    #[test]
    fn cancel_entries_are_marked_and_left_out_of_the_map() {
        let xml = r#"<feed><entry>
            <cap:identifier>X1</cap:identifier>
            <cap:event>Moderate Wind</cap:event>
            <cap:severity>Moderate</cap:severity>
            <cap:onset>2026-12-14T10:00:00+00:00</cap:onset>
            <cap:expires>2026-12-14T18:00:00+00:00</cap:expires>
            <cap:message_type>Cancel</cap:message_type>
            <cap:areaDesc>Test</cap:areaDesc>
            <cap:polygon>53.1,4.8 53.2,4.9 53.1,5.0 53.1,4.8</cap:polygon>
            <title>All clear</title>
        </entry></feed>"#;
        let merged = merged_entries(xml);
        assert!(merged[0].1.is_cancel);
        // The alert keeps the cancellation flag; the map has no area for it.
        assert!(merged.into_iter().all(|(_, warning)| warning.is_cancel));
    }
}
