//! DWD municipality-merged warning polygons (`dwd:Warnungen_Gemeinden_vereinigt`,
//! open WFS GeoJSON, no API key).

use crate::api::{get_json_url_limited, parse_ts, ApiResult};
use crate::storms::{parse_rings, point_in_rings, FeatureCollection, WFS_URL};
use crate::alerts::severity_rank;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use std::collections::HashMap;

const BODY_LIMIT: u64 = 8 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct WarningPoly {
    /// `(min_lat, max_lat, min_lon, max_lon)` for fast viewport & hit-test culling.
    pub bbox: (f64, f64, f64, f64),
    pub rings: Vec<Vec<(f64, f64)>>,
}

#[derive(Debug, Clone)]
pub struct WarningArea {
    pub event: String,
    pub severity: String,
    pub color: (f64, f64, f64),
    pub headline: String,
    pub description: String,
    pub instruction: Option<String>,
    pub onset: Option<String>,
    pub expires: Option<String>,
    pub polygons: Vec<WarningPoly>,
    /// MeteoAlarm EMMA region code used for exact map tap tests instead of
    /// the simplified display polygons; `None` tests `polygons` directly.
    pub hit_iso: Option<String>,
    pub hit_emma_ids: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct WarningMap {
    /// Sorted ascending by severity so higher warnings draw and hit-test on top.
    pub areas: Vec<WarningArea>,
}

impl WarningArea {
    pub fn is_expired(&self, now: DateTime<Utc>) -> bool {
        self.expires
            .as_deref()
            .and_then(parse_ts)
            .is_some_and(|exp| exp.with_timezone(&Utc) <= now)
    }

    pub fn onset_at(&self) -> Option<DateTime<Utc>> {
        self.onset
            .as_deref()
            .and_then(parse_ts)
            .map(|t| t.with_timezone(&Utc))
    }
}

impl WarningMap {
    pub fn is_empty(&self) -> bool {
        self.areas.is_empty()
    }

    /// Most severe active warning polygon containing `(lat, lon)`, preferring
    /// warnings that have already started over announced future ones.
    pub fn hit_test_at(&self, lat: f64, lon: f64, now: DateTime<Utc>) -> Option<&WarningArea> {
        // Tuple order is deliberate: started warnings outrank future ones, then
        // higher severity, then latest started / soonest upcoming onset.
        let key = |area: &WarningArea| {
            let onset = area.onset_at();
            let started = onset.is_none_or(|t| t <= now);
            let onset_order = match (started, onset) {
                (true, Some(t)) => t.timestamp(),
                (true, None) => i64::MIN,
                (false, Some(t)) => -t.timestamp(),
                (false, None) => i64::MAX,
            };
            (started, severity_rank(Some(&area.severity)), onset_order)
        };
        let mut emma_cache: Option<(String, Vec<&'static str>)> = None;
        let mut contains = |area: &WarningArea| {
            if area.is_expired(now) {
                return false;
            }
            if let Some(iso) = area.hit_iso.as_deref() {
                if !matches!(&emma_cache, Some((cached, _)) if cached == iso) {
                    emma_cache = Some((
                        iso.to_string(),
                        crate::provider::emma::codes_for_point(iso, lat, lon),
                    ));
                }
                let codes = &emma_cache.as_ref().expect("filled").1;
                area.hit_emma_ids
                    .iter()
                    .any(|id| codes.iter().any(|code| *code == id.as_str()))
            } else {
                point_in_polys(lat, lon, &area.polygons)
            }
        };
        self.areas
            .iter()
            .filter(|area| contains(area))
            .max_by_key(|area| key(area))
    }
}

/// Bounding-box warning polygons from a GeoJSON `Feature` or a bare geometry
/// (`Polygon` / `MultiPolygon`), shared by the non-DWD providers.
pub fn geojson_polygons(value: &serde_json::Value) -> Vec<WarningPoly> {
    let geom = value.get("geometry").unwrap_or(value);
    let kind = geom.get("type").and_then(|t| t.as_str()).unwrap_or("");
    let Some(coords) = geom.get("coordinates") else { return Vec::new() };
    let polygons: Vec<Vec<Vec<(f64, f64)>>> = match kind {
        "Polygon" => parse_rings(coords).into_iter().collect(),
        "MultiPolygon" => coords
            .as_array()
            .map(|arr| arr.iter().filter_map(parse_rings).collect())
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    polygons
        .into_iter()
        .filter_map(|rings| {
            let first = rings.first()?;
            let (mut min_lat, mut max_lat) = (f64::INFINITY, f64::NEG_INFINITY);
            let (mut min_lon, mut max_lon) = (f64::INFINITY, f64::NEG_INFINITY);
            for &(la, lo) in first {
                min_lat = min_lat.min(la);
                max_lat = max_lat.max(la);
                min_lon = min_lon.min(lo);
                max_lon = max_lon.max(lo);
            }
            Some(WarningPoly { bbox: (min_lat, max_lat, min_lon, max_lon), rings })
        })
        .collect()
}

/// True when any polygon (outer ring minus holes) contains the point.
pub fn point_in_polys(lat: f64, lon: f64, polys: &[WarningPoly]) -> bool {
    polys.iter().any(|p| {
        let (min_lat, max_lat, min_lon, max_lon) = p.bbox;
        (min_lat..=max_lat).contains(&lat)
            && (min_lon..=max_lon).contains(&lon)
            && point_in_rings(lat, lon, &p.rings)
    })
}

/// Fetch active German warning polygons around `(lat, lon)`. Outside Germany
/// returns empty. The map is centred on the user, so a local bbox (about
/// ±3.5 degrees, clamped to Germany) is enough for the visible area and far
/// cheaper than downloading the whole country every 10 minutes; polygons far
/// outside the bbox simply do not appear until the next fetch.
pub fn fetch(lat: f64, lon: f64, now: DateTime<Utc>) -> ApiResult<WarningMap> {
    if !(46.5..=55.5).contains(&lat) || !(5.0..=16.0).contains(&lon) {
        return Ok(WarningMap::default());
    }
    let bbox = format!(
        "BBOX(THE_GEOM,{:.4},{:.4},{:.4},{:.4},'EPSG:4326')",
        (lon - 3.5).max(5.5),
        (lat - 3.5).max(47.0),
        (lon + 3.5).min(15.5),
        (lat + 3.5).min(55.5),
    );
    let mut fc = fetch_page(&bbox, 2000)?;
    // A hard `count` cap can silently drop polygons in a nationwide storm.
    // GeoServer reports the full match count, so retry once when truncated.
    if let Some(matched) = fc.truncated_count() {
        eprintln!("DWD warning map truncated at 2000 of {matched}; refetching");
        match fetch_page(&bbox, matched.min(10_000) as u32) {
            Ok(full) => fc = full,
            Err(error) => eprintln!("DWD warning map refetch failed: {error}"),
        }
    }
    Ok(build(fc, now))
}

fn fetch_page(bbox: &str, count: u32) -> ApiResult<FeatureCollection<Props>> {
    let params = [
        ("service", "WFS".to_string()),
        ("version", "2.0.0".to_string()),
        ("request", "GetFeature".to_string()),
        ("typeNames", "dwd:Warnungen_Gemeinden_vereinigt".to_string()),
        ("outputFormat", "application/json".to_string()),
        (
            "propertyName",
            "THE_GEOM,IDENTIFIER,EVENT,SEVERITY,EC_AREA_COLOR,HEADLINE,DESCRIPTION,INSTRUCTION,EXPIRES"
                .to_string(),
        ),
        ("count", count.to_string()),
        ("CQL_FILTER", bbox.to_string()),
    ];
    get_json_url_limited(WFS_URL, &params, BODY_LIMIT)
}

#[cfg(test)]
pub fn parse(json: &str, now: DateTime<Utc>) -> ApiResult<WarningMap> {
    let fc: FeatureCollection<Props> =
        serde_json::from_str(json).map_err(|e| format!("warning map parse: {e}"))?;
    Ok(build(fc, now))
}

#[derive(Default, Deserialize)]
struct Props {
    #[serde(rename = "IDENTIFIER", default)]
    identifier: Option<String>,
    #[serde(rename = "EVENT", default)]
    event: Option<String>,
    #[serde(rename = "SEVERITY", default)]
    severity: Option<String>,
    #[serde(rename = "EC_AREA_COLOR", default)]
    ec_area_color: Option<String>,
    #[serde(rename = "HEADLINE", default)]
    headline: Option<String>,
    #[serde(rename = "DESCRIPTION", default)]
    description: Option<String>,
    #[serde(rename = "INSTRUCTION", default)]
    instruction: Option<String>,
    #[serde(rename = "EXPIRES", default)]
    expires: Option<String>,
}

/// EC_AREA_COLOR is "R G B" in 0..=255; fall back to severity colours when it
/// is missing or malformed.
fn parse_color(ec_area_color: Option<&str>, severity: &str) -> (f64, f64, f64) {
    if let Some(raw) = ec_area_color {
        let nums: Vec<f64> = raw
            .split_whitespace()
            .filter_map(|p| p.parse::<u8>().ok())
            .map(|v| v as f64 / 255.0)
            .collect();
        if nums.len() == 3 {
            return (nums[0], nums[1], nums[2]);
        }
    }
    match severity.to_ascii_lowercase().as_str() {
        "extreme" => (0.878, 0.106, 0.141),
        "severe" => (1.0, 0.47, 0.0),
        "moderate" => (0.965, 0.827, 0.176),
        _ => (0.208, 0.518, 0.894),
    }
}

/// Compute the bbox from the exterior ring only (holes stay inside it); the
/// caller guarantees rings[0] exists.
fn poly_with_bbox(rings: Vec<Vec<(f64, f64)>>) -> WarningPoly {
    let (mut min_lat, mut max_lat) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut min_lon, mut max_lon) = (f64::INFINITY, f64::NEG_INFINITY);
    for &(lat, lon) in &rings[0] {
        min_lat = min_lat.min(lat);
        max_lat = max_lat.max(lat);
        min_lon = min_lon.min(lon);
        max_lon = max_lon.max(lon);
    }
    WarningPoly {
        bbox: (min_lat, max_lat, min_lon, max_lon),
        rings,
    }
}

fn build(fc: FeatureCollection<Props>, now: DateTime<Utc>) -> WarningMap {
    let mut by_id: HashMap<String, usize> = HashMap::new();
    let mut areas: Vec<WarningArea> = Vec::new();

    for f in fc.features {
        if let Some(exp) = f.properties.expires.as_deref().and_then(parse_ts) {
            if exp.with_timezone(&Utc) <= now {
                continue;
            }
        }
        let Some(geom) = f.geometry else { continue };
        let mut polys = Vec::new();
        match geom.kind.as_str() {
            "Polygon" => {
                if let Some(rings) = parse_rings(&geom.coordinates) {
                    polys.push(poly_with_bbox(rings));
                }
            }
            "MultiPolygon" => {
                if let Some(arr) = geom.coordinates.as_array() {
                    for item in arr {
                        if let Some(rings) = parse_rings(item) {
                            polys.push(poly_with_bbox(rings));
                        }
                    }
                }
            }
            _ => {}
        }
        if polys.is_empty() {
            continue;
        }
        let id = f.properties.identifier.unwrap_or_default();
        // Polygons sharing an IDENTIFIER belong to one warning; keep the first
        // feature's metadata and append the additional polygons.
        if !id.is_empty() {
            if let Some(&idx) = by_id.get(&id) {
                areas[idx].polygons.extend(polys);
                continue;
            }
            by_id.insert(id.clone(), areas.len());
        }
        let severity = f.properties.severity.unwrap_or_default().to_ascii_lowercase();
        let color = parse_color(f.properties.ec_area_color.as_deref(), &severity);
        let instruction = f.properties.instruction.filter(|s| !s.trim().is_empty());
        areas.push(WarningArea {
            event: f.properties.event.unwrap_or_default(),
            severity,
            color,
            headline: f.properties.headline.unwrap_or_default(),
            description: f.properties.description.unwrap_or_default(),
            instruction,
            onset: None,
            expires: f.properties.expires,
            polygons: polys,
            hit_iso: None,
            hit_emma_ids: Vec::new(),
        });
    }

    areas.sort_by_key(|a| severity_rank(Some(&a.severity)));
    WarningMap { areas }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_merges_filters_and_hit_tests_fixture() {
        let json = include_str!("../../../tests/fixtures/warning_map.json");
        let active_at = parse_ts("2026-12-02T20:00:00Z").unwrap().with_timezone(&Utc);
        let map = parse(json, active_at).unwrap();
        // Fixture has 3 features, two sharing one IDENTIFIER -> merged to 2.
        assert_eq!(map.areas.len(), 2);
        assert_eq!(map.areas[0].polygons.len(), 2);
        // EC_AREA_COLOR "255 235 59" -> yellow.
        assert!((map.areas[0].color.0 - 1.0).abs() < 1e-6);

        // Inside second polygon of first warning (near 50.30, 6.90), outside its hole.
        let hit = map.hit_test_at(50.30, 6.90, active_at).expect("hit inside warning");
        assert_eq!(hit.event, "FROST");
        // Outside Germany.
        assert!(map.hit_test_at(48.85, 2.35, active_at).is_none());

        // Past expiry hides expired warnings.
        let expired_at = parse_ts("2026-12-04T00:00:00Z").unwrap().with_timezone(&Utc);
        assert!(parse(json, expired_at).unwrap().is_empty());
    }

    #[test]
    fn active_filters_expired_warnings() {
        let expired = WarningArea {
            event: "FROST".into(), severity: "moderate".into(), color: (1.0, 0.47, 0.0),
            headline: "Old".into(), description: String::new(), instruction: None,
            onset: None,
            expires: Some("2026-12-17T18:00:00+00:00".into()),
            polygons: vec![WarningPoly {
                bbox: (50.0, 51.0, 8.0, 9.0),
                rings: vec![vec![(50.0, 8.0), (50.0, 9.0), (51.0, 9.0), (51.0, 8.0), (50.0, 8.0)]],
            }],
            hit_iso: None,
            hit_emma_ids: Vec::new(),
        };
        let map = WarningMap { areas: vec![expired] };
        let before = parse_ts("2026-12-17T17:00:00Z").unwrap().with_timezone(&Utc);
        let after = parse_ts("2026-12-17T19:00:00Z").unwrap().with_timezone(&Utc);
        assert!(map.hit_test_at(50.5, 8.5, before).is_some());
        assert!(map.hit_test_at(50.5, 8.5, after).is_none());
        let before_json: serde_json::Value =
            serde_json::from_str(&to_geojson_at(&map, before)).unwrap();
        assert_eq!(before_json["features"].as_array().unwrap().len(), 1);
        let after_json: serde_json::Value =
            serde_json::from_str(&to_geojson_at(&map, after)).unwrap();
        assert!(after_json["features"].as_array().unwrap().is_empty());
    }

    #[test]
    fn hit_test_prefers_higher_severity() {
        let json = r#"{
            "type": "FeatureCollection",
            "features": [
                {
                    "type": "Feature",
                    "geometry": { "type": "Polygon", "coordinates": [[[8.0, 50.0], [9.0, 50.0], [9.0, 51.0], [8.0, 51.0], [8.0, 50.0]]] },
                    "properties": { "IDENTIFIER": "a", "EVENT": "FROST", "SEVERITY": "Minor", "HEADLINE": "Minor", "DESCRIPTION": "d" }
                },
                {
                    "type": "Feature",
                    "geometry": { "type": "Polygon", "coordinates": [[[8.2, 50.2], [8.8, 50.2], [8.8, 50.8], [8.2, 50.8], [8.2, 50.2]]] },
                    "properties": { "IDENTIFIER": "b", "EVENT": "STURM", "SEVERITY": "Severe", "HEADLINE": "Severe", "DESCRIPTION": "d" }
                }
            ]
        }"#;
        let map = parse(json, Utc::now()).unwrap();
        let hit = map.hit_test_at(50.5, 8.5, Utc::now()).expect("overlap hit");
        assert_eq!(hit.event, "STURM");
    }

    #[test]
    fn hit_test_prefers_started_warning_over_higher_future_severity() {
        let rings = vec![vec![(41.0, 12.0), (41.0, 13.0), (42.0, 13.0), (42.0, 12.0), (41.0, 12.0)]];
        let map = WarningMap { areas: vec![
            WarningArea {
                event: "WIND".into(), severity: "moderate".into(), color: (1.0, 0.8, 0.0),
                headline: "Wind".into(), description: String::new(), instruction: None,
                onset: Some("2026-12-17T19:00:00+01:00".into()), expires: None,
                polygons: vec![WarningPoly { bbox: (41.0, 42.0, 12.0, 13.0), rings: rings.clone() }],
                hit_iso: None,
                hit_emma_ids: Vec::new(),
            },
            WarningArea {
                event: "RAIN".into(), severity: "severe".into(), color: (1.0, 0.5, 0.0),
                headline: "Rain".into(), description: String::new(), instruction: None,
                onset: Some("2026-12-18T01:00:00+01:00".into()), expires: None,
                polygons: vec![WarningPoly { bbox: (41.0, 42.0, 12.0, 13.0), rings }],
                hit_iso: None,
                hit_emma_ids: Vec::new(),
            },
        ]};
        let now = parse_ts("2026-12-17T20:00:00Z").unwrap().with_timezone(&Utc);
        let hit = map.hit_test_at(41.5, 12.5, now).expect("overlap hit");
        assert_eq!(hit.event, "WIND");
    }
}

/// GeoJSON FeatureCollection for MapLibre fill/line layers. Properties:
/// `severity`, `color_hex`, `area_index` (into `WarningMap.areas`), `event`, `headline`.
/// Expired areas are skipped without cloning the map first.
pub fn to_geojson_at(map: &WarningMap, now: DateTime<Utc>) -> String {
    let mut features = Vec::new();
    for (area_index, area) in map.areas.iter().enumerate() {
        if area.is_expired(now) {
            continue;
        }
        let to_hex = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        let color_hex = format!("#{:02x}{:02x}{:02x}", to_hex(area.color.0), to_hex(area.color.1), to_hex(area.color.2));
        for poly in &area.polygons {
            let rings: Vec<Vec<[f64; 2]>> = poly.rings.iter()
                .map(|ring| {
                    let mut coords: Vec<[f64; 2]> = ring.iter().map(|&(lat, lon)| [lon, lat]).collect();
                    if let (Some(&first), Some(&last)) = (coords.first(), coords.last()) {
                        if first != last {
                            coords.push(first);
                        }
                    }
                    coords
                }).collect();
            features.push(serde_json::json!({
                "type": "Feature",
                "geometry": { "type": "Polygon", "coordinates": rings },
                "properties": {
                    "severity": area.severity,
                    "color_hex": color_hex,
                    "area_index": area_index,
                    "event": area.event,
                    "headline": area.headline,
                    "expires": area.expires,
                },
            }));
        }
    }
    serde_json::json!({ "type": "FeatureCollection", "features": features }).to_string()
}

#[cfg(test)]
mod geojson_tests {
    use super::*;

    #[test]
    fn geojson_uses_lon_lat_order_and_properties() {
        let map = WarningMap { areas: vec![WarningArea {
            event: "STURM".into(), severity: "severe".into(), color: (1.0, 0.47, 0.0),
            headline: "Storm".into(), description: String::new(), instruction: None,
            onset: None, expires: None,
            polygons: vec![WarningPoly {
                bbox: (50.0, 51.0, 8.0, 9.0),
                rings: vec![vec![(50.0, 8.0), (50.0, 9.0), (51.0, 9.0), (51.0, 8.0)]],
            }],
            hit_iso: None,
            hit_emma_ids: Vec::new(),
        }]};
        let v: serde_json::Value = serde_json::from_str(&to_geojson_at(&map, Utc::now())).unwrap();
        assert_eq!(v["type"], "FeatureCollection");
        let f = &v["features"][0];
        assert_eq!(f["geometry"]["coordinates"][0][0], serde_json::json!([8.0, 50.0]));
        let ring = f["geometry"]["coordinates"][0].as_array().unwrap();
        assert_eq!(ring.first(), ring.last(), "GeoJSON linear rings must be closed");
        assert_eq!(f["properties"]["severity"], "severe");
        assert_eq!(f["properties"]["color_hex"], "#ff7800");
        assert_eq!(f["properties"]["area_index"], 0);
    }
}
