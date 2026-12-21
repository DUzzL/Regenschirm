//! Packed offline country and division outlines.
//!
//! Generated once from the readable tables; the format is documented in
//! `examples/check_geo_regions.rs`, which also verifies that re-encoding
//! reproduces `geo_regions.bin` byte for byte. Do not edit the binary by hand.
//!
//! Five sections are compiled in and decoded lazily once per process:
//! - `COUNTRIES`: provider routing rings used by `geo::resolve`;
//! - `EU_COUNTRIES`: coarser European rings for MeteoAlarm/flood country
//!   lookup;
//! - `PL_DIVISIONS`: Polish voivodeships for IMGW warning maps;
//! - `IE_COUNTIES`: Irish counties for Met Éireann warning maps;
//! - `CAP_COUNTRIES`: 25 African country rings for national CAP v1.2 feeds.
//!
//! Country and EU rings are keyed by ISO alpha-2 and carry empty names;
//! division/county rings carry numeric or `EIxx` codes and display names.
//!
//! Coordinates are i32 origins plus i16 deltas in 1/100000 degree (~1 m),
//! so lookup is offline and needs no download. The tests validate every
//! coordinate against its bbox and pin a golden hash of the packed tables.

use std::sync::OnceLock;

const DATA: &[u8] = include_bytes!("geo_regions.bin");
const MAGIC: &[u8; 4] = b"GEO1";
const VERSION: u16 = 1;
const SCALE: f64 = 100000.0;

const COUNTRIES: u8 = 0;
const EU_COUNTRIES: u8 = 1;
const PL_DIVISIONS: u8 = 2;
const IE_COUNTIES: u8 = 3;
const CAP_COUNTRIES: u8 = 4;

pub struct Region {
    /// ISO alpha-2 for countries/EU rings, division code for PL/IE.
    pub code: String,
    /// Display name; empty for country/EU rings, populated for PL/IE divisions.
    pub name: String,
    /// `(min_lat, min_lon, max_lat, max_lon)`. Note the axis order differs
    /// from `emma::Region::bbox` (`min_lat, max_lat, min_lon, max_lon`).
    pub bbox: (f64, f64, f64, f64),
    /// Closed `(lat, lon)` rings; the closing edge back to the first vertex
    /// is implicit and not repeated.
    pub rings: Vec<Vec<(f64, f64)>>,
}

struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.pos.checked_add(n)?;
        let slice = self.data.get(self.pos..end)?;
        self.pos = end;
        Some(slice)
    }

    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }

    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }

    fn i16(&mut self) -> Option<i16> {
        Some(i16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }

    fn i32(&mut self) -> Option<i32> {
        Some(i32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
}

/// Slice of section `kind`, or `None` on bad magic/version or out-of-range
/// table offsets. Callers turn `None` into an empty table so a corrupt data
/// file degrades to Open-Meteo routing instead of panicking.
fn section(kind: u8) -> Option<&'static [u8]> {
    if DATA.get(..4)? != MAGIC {
        return None;
    }
    if u16::from_le_bytes(DATA.get(4..6)?.try_into().ok()?) != VERSION {
        return None;
    }
    let count = u16::from_le_bytes(DATA.get(6..8)?.try_into().ok()?);
    for index in 0..count as usize {
        let at = 8 + index * 9;
        if *DATA.get(at)? != kind {
            continue;
        }
        let offset = u32::from_le_bytes(DATA.get(at + 1..at + 5)?.try_into().ok()?) as usize;
        let len = u32::from_le_bytes(DATA.get(at + 5..at + 9)?.try_into().ok()?) as usize;
        return DATA.get(offset..offset.checked_add(len)?);
    }
    None
}

/// Decode one section: u16 region count; per region length-prefixed UTF-8
/// code and name, four i32 bbox values, u16 ring count; per ring one or
/// more chunks (u16 point count, i32 first lat/lon, then i16 deltas per
/// additional point). Truncation, invalid UTF-8 or trailing bytes reject
/// the whole table.
fn parse_section(data: &[u8]) -> Option<Vec<Region>> {
    let mut cur = Cursor { data, pos: 0 };
    let count = cur.u16()?;
    let mut out = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let code_len = cur.u8()? as usize;
        let code = std::str::from_utf8(cur.take(code_len)?).ok()?.to_string();
        let name_len = cur.u8()? as usize;
        let name = std::str::from_utf8(cur.take(name_len)?).ok()?.to_string();
        let bbox = (
            f64::from(cur.i32()?) / SCALE,
            f64::from(cur.i32()?) / SCALE,
            f64::from(cur.i32()?) / SCALE,
            f64::from(cur.i32()?) / SCALE,
        );
        let ring_count = cur.u16()?;
        let mut rings = Vec::with_capacity(ring_count as usize);
        for _ in 0..ring_count {
            let chunk_count = cur.u16()?;
            let mut ring = Vec::new();
            for _ in 0..chunk_count {
                let points = cur.u16()?;
                let mut lat = cur.i32()?;
                let mut lon = cur.i32()?;
                ring.push((f64::from(lat) / SCALE, f64::from(lon) / SCALE));
                for _ in 1..points {
                    lat += i32::from(cur.i16()?);
                    lon += i32::from(cur.i16()?);
                    ring.push((f64::from(lat) / SCALE, f64::from(lon) / SCALE));
                }
            }
            rings.push(ring);
        }
        out.push(Region { code, name, bbox, rings });
    }
    if cur.pos != data.len() {
        return None;
    }
    Some(out)
}

/// Parse once and leak the table for a `'static` slice; failure yields an
/// empty table rather than failing app startup.
fn load(kind: u8) -> &'static [Region] {
    section(kind)
        .and_then(parse_section)
        .map(|regions| Box::leak(regions.into_boxed_slice()) as &'static [Region])
        .unwrap_or(&[])
}

// Lazily decoded, process-wide table accessor. The OnceLock keeps the
// leaked `'static` slice so repeated lookups never re-parse the binary.
macro_rules! table {
    ($name:ident, $kind:expr) => {
        pub fn $name() -> &'static [Region] {
            static TABLE: OnceLock<&'static [Region]> = OnceLock::new();
            TABLE.get_or_init(|| load($kind))
        }
    };
}

table!(countries, COUNTRIES);
table!(eu_countries, EU_COUNTRIES);
table!(pl_divisions, PL_DIVISIONS);
table!(ie_counties, IE_COUNTIES);
table!(cap_countries, CAP_COUNTRIES);

#[cfg(test)]
mod tests {
    use super::*;

    fn check(table: &[Region], expected: usize) {
        assert_eq!(table.len(), expected);
        for region in table {
            assert!(!region.code.is_empty());
            assert!(!region.rings.is_empty(), "{}", region.code);
            for ring in &region.rings {
                assert!(!ring.is_empty(), "{}", region.code);
                for &(lat, lon) in ring {
                    assert!(
                        (region.bbox.0..=region.bbox.2).contains(&lat)
                            && (region.bbox.1..=region.bbox.3).contains(&lon),
                        "{} point outside bbox",
                        region.code
                    );
                }
            }
        }
    }

    #[test]
    fn packed_tables_decode_completely() {
        check(countries(), 36);
        check(eu_countries(), 23);
        check(pl_divisions(), 16);
        check(ie_counties(), 26);
        check(cap_countries(), 25);
    }

    #[test]
    fn codes_and_names_survive_packing() {
        assert!(countries().iter().any(|r| r.code == "DE"));
        assert!(eu_countries().iter().any(|r| r.code == "FR" && r.name.is_empty()));
        let pl = pl_divisions().iter().find(|r| r.code == "02").unwrap();
        assert_eq!(pl.name, "dolnośląskie");
        let ie = ie_counties().iter().find(|r| r.code == "EI01").unwrap();
        assert_eq!(ie.name, "Carlow");
    }

    /// Golden hash over every decoded coordinate: catches any silent change in
    /// the packed outlines, including EU feed rings and PL/IE divisions.
    #[test]
    fn packing_matches_recorded_coordinates() {
        fn mix(hash: &mut u64, bytes: &[u8]) {
            for &byte in bytes {
                *hash ^= u64::from(byte);
                *hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
        fn hash_tables(tables: &[&[Region]]) -> u64 {
            let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
            for table in tables {
                mix(&mut hash, &(table.len() as u64).to_le_bytes());
                for region in *table {
                    mix(&mut hash, region.code.as_bytes());
                    mix(&mut hash, &[0]);
                    mix(&mut hash, region.name.as_bytes());
                    mix(&mut hash, &[1]);
                    for value in [region.bbox.0, region.bbox.1, region.bbox.2, region.bbox.3] {
                        mix(&mut hash, &value.to_bits().to_le_bytes());
                    }
                    mix(&mut hash, &(region.rings.len() as u64).to_le_bytes());
                    for ring in &region.rings {
                        mix(&mut hash, &(ring.len() as u64).to_le_bytes());
                        for &(lat, lon) in ring {
                            mix(&mut hash, &lat.to_bits().to_le_bytes());
                            mix(&mut hash, &lon.to_bits().to_le_bytes());
                        }
                    }
                }
            }
            hash
        }
        let hash = hash_tables(&[countries(), eu_countries(), pl_divisions(), ie_counties()]);
        assert_eq!(
            hash, 17_733_282_504_232_371_430,
            "update the golden hash after reviewing the data: {hash}"
        );
        let cap_hash = hash_tables(&[cap_countries()]);
        assert_eq!(
            cap_hash, 13_525_102_260_427_656_999,
            "update the CAP golden hash after reviewing the data: {cap_hash}"
        );
    }
}
