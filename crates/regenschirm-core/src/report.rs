//! DWD regional weather report & warning situation (`VHDL01_*_latest.json`, no key).
//! Text is provided in German by DWD.

use crate::api::{get_json_url, ApiResult};
use crate::i18n::{tr, tr_fmt};
use crate::pollen::distance_km;
use crate::units::Units;
use serde::{Deserialize, Serialize};

pub const BASE: &str = "https://opendata.dwd.de/weather/text_forecasts/json";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReportForecast {
    pub title: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DwdReport {
    pub region: String,
    pub area_name: String,
    pub office: String,
    pub issued: String,
    pub headline: String,
    pub synoptic: String,
    pub warn_short: String,
    pub warn_medium: String,
    pub forecasts: Vec<ReportForecast>,
}

/// Provider-neutral name for the regional text report.
pub type TextReport = DwdReport;

const REGIONS: [(&str, f64, f64); 17] = [
    ("Baden-Wuerttemberg", 48.66, 9.05),
    ("Berlin", 52.52, 13.40),
    ("Brandenburg", 52.41, 13.06),
    ("Bremen", 53.08, 8.80),
    ("Hamburg", 53.55, 9.99),
    ("Hessen", 50.65, 9.16),
    ("Mecklenburg-Vorpommern", 53.61, 12.43),
    ("Niedersachsen", 52.64, 9.85),
    ("Nordbayern", 49.79, 10.90),
    ("Nordrhein-Westfalen", 51.43, 7.66),
    ("Rheinland-Pfalz", 50.11, 7.31),
    ("Saarland", 49.39, 7.02),
    ("Sachsen-Anhalt", 51.95, 11.69),
    ("Sachsen", 51.10, 13.20),
    ("Schleswig-Holstein", 54.22, 9.70),
    ("Suedbayern", 48.14, 11.58),
    ("Thueringen", 50.90, 11.04),
];

/// Map a DWD state name or coordinate inside Germany to one of the 17 VHDL01 regions.
pub fn region_for(state: Option<&str>, lat: f64, lon: f64) -> Option<&'static str> {
    if let Some(s) = state {
        let lower = s.to_ascii_lowercase();
        if lower.contains("baden") { return Some("Baden-Wuerttemberg"); }
        if lower.contains("bayern") {
            return Some(if lat >= 49.0 { "Nordbayern" } else { "Suedbayern" });
        }
        if lower == "berlin" { return Some("Berlin"); }
        if lower.contains("brandenburg") { return Some("Brandenburg"); }
        if lower == "bremen" { return Some("Bremen"); }
        if lower == "hamburg" { return Some("Hamburg"); }
        if lower.contains("hessen") { return Some("Hessen"); }
        if lower.contains("mecklenburg") { return Some("Mecklenburg-Vorpommern"); }
        if lower.contains("niedersachsen") { return Some("Niedersachsen"); }
        if lower.contains("nordrhein") { return Some("Nordrhein-Westfalen"); }
        if lower.contains("rheinland") { return Some("Rheinland-Pfalz"); }
        if lower.contains("saarland") { return Some("Saarland"); }
        // Check "sachsen-anhalt" before "sachsen": the shorter name is a substring.
        if lower.contains("sachsen-anhalt") { return Some("Sachsen-Anhalt"); }
        if lower.contains("sachsen") { return Some("Sachsen"); }
        if lower.contains("schleswig") { return Some("Schleswig-Holstein"); }
        if lower.contains("thüringen") || lower.contains("thueringen") { return Some("Thueringen"); }
    }
    if !(47.2..=55.1).contains(&lat) || !(5.8..=15.1).contains(&lon) {
        return None;
    }
    REGIONS
        .iter()
        .map(|(name, r_lat, r_lon)| (distance_km(lat, lon, *r_lat, *r_lon), *name))
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .filter(|(d, _)| *d <= 250.0)
        .map(|(_, name)| name)
}

#[derive(Deserialize)]
struct RawReport {
    #[serde(default)]
    office: String,
    #[serde(default)]
    issued: String,
    #[serde(default)]
    sections: Vec<RawSection>,
}

#[derive(Deserialize)]
struct RawSection {
    #[serde(default)]
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    area: Vec<RawArea>,
}

#[derive(Deserialize)]
struct RawArea {
    #[serde(default)]
    name: String,
    #[serde(default)]
    elements: Vec<RawElement>,
}

#[derive(Deserialize)]
struct RawElement {
    #[serde(default)]
    text: String,
}

pub fn fetch(lat: f64, lon: f64, state: Option<&str>) -> ApiResult<Option<DwdReport>> {
    let Some(region) = region_for(state, lat, lon) else {
        return Ok(None);
    };
    let url = format!("{BASE}/VHDL01_{region}_latest.json");
    let raw: RawReport = get_json_url(&url, &[])?;
    Ok(Some(parse_raw(region, raw)))
}

/// Map DWD VHDL01 section ids (HEADER, SYNOPTIC, WARND1/3, FORECAST*) into
/// the flat report fields; only the first area of each section is used.
fn parse_raw(region: &str, raw: RawReport) -> DwdReport {
    let mut area_name = String::new();
    let mut headline = String::new();
    let mut synoptic = String::new();
    let mut warn_short = String::new();
    let mut warn_medium = String::new();
    let mut forecasts = Vec::new();

    for sec in raw.sections {
        let Some(first_area) = sec.area.first() else { continue };
        if area_name.is_empty() && !first_area.name.is_empty() {
            area_name = first_area.name.clone();
        }
        let text = first_area
            .elements
            .iter()
            .map(|e| e.text.trim())
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        if text.is_empty() {
            continue;
        }
        match sec.id.as_str() {
            "HEADER" => headline = text,
            "SYNOPTIC" => synoptic = text,
            "WARND1" => warn_short = text,
            "WARND3" => warn_medium = text,
            id if id.starts_with("FORECAST") => {
                forecasts.push(ReportForecast { title: sec.title, text });
            }
            _ => {}
        }
    }

    DwdReport {
        region: region.to_string(),
        area_name,
        office: raw.office,
        issued: raw.issued,
        headline,
        synoptic,
        warn_short,
        warn_medium,
        forecasts,
    }
}

/// Plain-text version of a provider report for the clipboard or share sheet.
pub fn format_share_text(report: &DwdReport, units: &Units) -> String {
    let mut lines: Vec<String> = Vec::new();
    if report.area_name.trim().is_empty() {
        lines.push(tr("Weather report"));
    } else {
        lines.push(tr_fmt(
            "Weather report · {area}",
            &[("area", &report.area_name)],
        ));
    }
    if !report.headline.trim().is_empty() {
        lines.push(report.headline.trim().to_string());
    }
    if !report.office.trim().is_empty() {
        let issued = crate::api::parse_ts(&report.issued)
            .map(|ts| units.clock(&ts))
            .unwrap_or_default();
        lines.push(if issued.is_empty() {
            report.office.trim().to_string()
        } else {
            format!("{} · {}", report.office.trim(), issued)
        });
    }
    if !report.synoptic.trim().is_empty() {
        lines.push(String::new());
        lines.push(tr("Synoptic situation"));
        lines.push(report.synoptic.trim().to_string());
    }
    for forecast in &report.forecasts {
        if forecast.title.trim().is_empty() && forecast.text.trim().is_empty() {
            continue;
        }
        lines.push(String::new());
        if !forecast.title.trim().is_empty() {
            lines.push(forecast.title.trim().to_string());
        }
        if !forecast.text.trim().is_empty() {
            lines.push(forecast.text.trim().to_string());
        }
    }
    if !report.warn_short.trim().is_empty() || !report.warn_medium.trim().is_empty() {
        lines.push(String::new());
        lines.push(tr("Warning outlook"));
        if !report.warn_short.trim().is_empty() {
            lines.push(report.warn_short.trim().to_string());
        }
        if !report.warn_medium.trim().is_empty() {
            lines.push(report.warn_medium.trim().to_string());
        }
    }
    lines.join("\n").trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn region_mapping_covers_states_bavaria_split_and_abroad() {
        assert_eq!(region_for(Some("Berlin"), 52.52, 13.40), Some("Berlin"));
        assert_eq!(region_for(Some("Bayern"), 48.14, 11.58), Some("Suedbayern"));
        assert_eq!(region_for(Some("Bayern"), 49.45, 11.08), Some("Nordbayern"));
        assert_eq!(region_for(Some("Thüringen"), 50.98, 11.03), Some("Thueringen"));
        assert_eq!(region_for(None, 53.55, 9.99), Some("Hamburg"));
        assert_eq!(region_for(None, 48.85, 2.35), None);
    }

    #[test]
    fn parses_vhdl01_fixture() {
        let raw: RawReport =
            serde_json::from_str(include_str!("../../../tests/fixtures/vhdl01.json")).unwrap();
        let report = parse_raw("Berlin", raw);
        assert_eq!(report.area_name, "Berlin");
        assert!(!report.headline.is_empty());
        assert!(!report.synoptic.is_empty());
        assert!(!report.warn_short.is_empty());
        assert_eq!(report.forecasts.len(), 4);
    }

    #[test]
    fn share_text_contains_report_sections() {
        let raw: RawReport =
            serde_json::from_str(include_str!("../../../tests/fixtures/vhdl01.json")).unwrap();
        let report = parse_raw("Berlin", raw);
        let units = Units::from_keys("c", "kmh", "hpa", "mm", "m", false, false);
        let text = format_share_text(&report, &units);
        assert!(text.contains("Weather report · Berlin"), "{text}");
        assert!(text.contains(&report.headline), "{text}");
        assert!(text.contains(&report.office), "{text}");
        assert!(text.contains("Synoptic situation"), "{text}");
        assert!(text.contains(&report.synoptic), "{text}");
        assert!(text.contains(&report.forecasts[0].title), "{text}");
        assert!(text.contains("Warning outlook"), "{text}");
        assert!(text.contains(&report.warn_short), "{text}");
        assert!(!text.contains("\n\n\n"), "no trailing blank blocks: {text:?}");
    }
}
