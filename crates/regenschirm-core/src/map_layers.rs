//! Optional raster map layers from a provider WMS (DWD GeoServer).
//! Only providers whose WMS serves finished PNGs are exposed; the frontends
//! draw the image georeferenced over the map. There is no precipitation-phase
//! raster on the DWD GeoServer, so the satellite composite is the only layer.

use crate::api::{ApiResult, get_bytes_url};

/// One selectable raster overlay layer.
pub struct MapLayer {
    pub id: &'static str,
    /// Translation key for the layer toggle.
    pub title_key: &'static str,
    pub attribution: &'static str,
    layer: &'static str,
    style: &'static str,
}

const DWD_BASE: &str = "https://maps.dwd.de/geoserver/dwd/wms";
const BODY_LIMIT: u64 = 4 * 1024 * 1024;

pub const SATELLITE: MapLayer = MapLayer {
    id: "satellite",
    title_key: "Satellite",
    attribution: "DWD GeoServer",
    layer: "Satellite_meteosat_1km_euat_rgb_day_hrv_and_night_ir108_3h",
    style: "raster",
};

/// Layers the active provider can serve for this place.
pub fn layers(lat: f64, lon: f64) -> &'static [MapLayer] {
    if crate::provider::capabilities_for(lat, lon).map_layers {
        &[SATELLITE]
    } else {
        &[]
    }
}

/// A fetched WMS image and its WGS84 bounds in degrees.
pub struct MapLayerImage {
    pub png: Vec<u8>,
    pub north: f64,
    pub south: f64,
    pub west: f64,
    pub east: f64,
}

fn request(layer: &MapLayer, bbox: &str) -> Vec<(&'static str, String)> {
    vec![
        ("service", "WMS".to_string()),
        ("version", "1.3.0".to_string()),
        ("request", "GetMap".to_string()),
        ("layers", layer.layer.to_string()),
        ("styles", layer.style.to_string()),
        // The DWD satellite layers are only published in EPSG:4326; WMS 1.3.0
        // takes the bbox in lat/lon axis order for that CRS.
        ("crs", "EPSG:4326".to_string()),
        ("bbox", bbox.to_string()),
        ("width", "512".to_string()),
        ("height", "512".to_string()),
        ("format", "image/png".to_string()),
        ("transparent", "true".to_string()),
    ]
}

/// Fetch one layer around the place. `radius_m` matches the radar coverage so
/// the image and the radar overlay share the same footprint.
pub fn fetch(id: &str, lat: f64, lon: f64, radius_m: f64) -> ApiResult<MapLayerImage> {
    let layer = layers(lat, lon)
        .iter()
        .find(|layer| layer.id == id)
        .ok_or_else(|| "map layer not available".to_string())?;
    let (_, _, _, _, north, south, west, east) =
        crate::provider::wms_mercator_box(lat, lon, radius_m);
    let bbox = format!("{south},{west},{north},{east}");
    let png = get_bytes_url(DWD_BASE, &request(layer, &bbox), BODY_LIMIT)?;
    if !png.starts_with(b"\x89PNG") {
        return Err("map layer response is not a PNG".to_string());
    }
    Ok(MapLayerImage { png, north, south, west, east })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn satellite_is_only_offered_where_dwd_serves() {
        assert!(layers(52.52, 13.405).iter().any(|l| l.id == "satellite"));
        assert!(layers(48.2, 16.37).is_empty());
        assert!(layers(40.71, -74.0).is_empty());
    }

    #[test]
    fn wms_request_uses_lat_lon_axis_order_and_png() {
        let params = request(&SATELLITE, "51.1,11.2,53.8,15.6");
        let get = |key: &str| params.iter().find(|(k, _)| *k == key).map(|(_, v)| v.as_str());
        assert_eq!(get("version"), Some("1.3.0"));
        assert_eq!(get("request"), Some("GetMap"));
        assert_eq!(get("crs"), Some("EPSG:4326"));
        assert_eq!(get("bbox"), Some("51.1,11.2,53.8,15.6"));
        assert_eq!(get("format"), Some("image/png"));
        assert_eq!(get("layers"), Some(SATELLITE.layer));
    }

    #[test]
    fn satellite_fixture_decodes_as_an_overlay() {
        let png = include_bytes!("../../../tests/fixtures/dwd_satellite.png");
        let image = crate::radar::overlay_from_png(png, 53.8, 51.1, 11.2, 15.6, false)
            .expect("fixture decodes");
        assert_eq!(image.width, 96);
        assert_eq!(image.height, 96);
        assert_eq!(image.north, 53.8);
        assert_eq!(image.rgba[3], 255, "satellite keeps its opaque alpha");
    }
}
