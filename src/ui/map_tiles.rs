//! OpenFreeMap vector tiles, style preparation and the map's drawing caches.
//!
//! - `VectorTileSource` is a custom libshumate DataSource: fetches vector tiles
//!   off the main thread with a custom user agent and on-disk cache, then emits
//!   them back on the GTK main thread.
//! - `load_style` fetches and trims OpenFreeMap styles to the subset
//!   libshumate 1.7 parses, caching style, TileJSON and sprites.
//! - `RadarRenderCache` and `MapLayerCache` memoize projected Cairo surfaces
//!   keyed by frame generation and viewport, so panning and playback stay cheap.

use glib::subclass::prelude::*;
use shumate::prelude::*;
use std::cell::RefCell;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::radar;

const STYLE_BRIGHT_URL: &str = "https://tiles.openfreemap.org/styles/bright";
const STYLE_FIORD_URL: &str = "https://tiles.openfreemap.org/styles/fiord";
const TILEJSON_URL: &str = "https://tiles.openfreemap.org/planet";
const STYLE_MAX_AGE_SECS: u64 = 24 * 60 * 60;
const SPRITE_MAX_AGE_SECS: u64 = 7 * 24 * 60 * 60;
const STYLE_BODY_LIMIT: u64 = 4 * 1024 * 1024;
const TILE_BODY_LIMIT: u64 = 4 * 1024 * 1024;
const SPRITE_BODY_LIMIT: u64 = 4 * 1024 * 1024;
// ---------------- OpenFreeMap vector tiles (custom UA + file cache) ----------------

mod vector_imp {
    use super::*;
    use shumate::subclass::prelude::*;
    use std::future::Future;
    use std::pin::Pin;

    #[derive(Default)]
    pub struct VectorTileSource {
        pub url: RefCell<String>,
        pub cache_dir: RefCell<PathBuf>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VectorTileSource {
        const NAME: &'static str = "RegenschirmVectorTileSource";
        type Type = super::VectorTileSource;
        type ParentType = shumate::DataSource;
    }
    impl ObjectImpl for VectorTileSource {}
    impl DataSourceImpl for VectorTileSource {
        fn tile_data_future(&self, _x: i32, _y: i32, _z: i32)
            -> Pin<Box<dyn Future<Output = Result<glib::Bytes, glib::Error>> + 'static>>
        {
            // The future API is broken in libshumate-rs 0.8 (task without source
            // object); requests go through start_request below instead.
            Box::pin(async {
                Err(glib::Error::new(gio::IOErrorEnum::NotSupported, "use start_request"))
            })
        }

        fn start_request(
            &self, x: i32, y: i32, z: i32, cancellable: Option<gio::Cancellable>,
        ) -> Option<shumate::DataSourceRequest> {
            let req = shumate::DataSourceRequest::new(x, y, z);
            let url = self.url.borrow().clone();
            let cache = self.cache_dir.borrow().clone();
            fulfill(req.clone(), cancellable, move || fetch_vector_tile(&url, &cache, x, y, z));
            Some(req)
        }
    }
}

glib::wrapper! {
    pub struct VectorTileSource(ObjectSubclass<vector_imp::VectorTileSource>) @extends shumate::DataSource;
}

impl VectorTileSource {
    pub(super) fn new(url: String, cache_dir: PathBuf) -> Self {
        let obj: Self = glib::Object::new();
        obj.imp().url.replace(url);
        obj.imp().cache_dir.replace(cache_dir);
        obj
    }

    pub(super) fn set_url(&self, url: String) { self.imp().url.replace(url); }
}

/// Run blocking IO on the pool and complete the libshumate request on the GTK
/// main thread, dropping the result if the request was cancelled meanwhile.
fn fulfill<F>(
    req: shumate::DataSourceRequest,
    cancellable: Option<gio::Cancellable>,
    work: F,
) where
    F: FnOnce() -> Result<Vec<u8>, String> + Send + 'static,
{
    glib::MainContext::default().spawn_local(async move {
        let cancelled = cancellable.clone();
        let res = gio::spawn_blocking(move || {
            if cancelled.as_ref().is_some_and(|c| c.is_cancelled()) {
                return Err("cancelled".to_string());
            }
            work()
        })
        .await;
        if cancellable.map(|c| c.is_cancelled()).unwrap_or(false) { return; }
        match res {
            Ok(Ok(bytes)) => req.emit_data(&glib::Bytes::from(&bytes[..]), true),
            Ok(Err(e)) => req.emit_error(&glib::Error::new(gio::IOErrorEnum::Failed, &e)),
            Err(_) => req.emit_error(&glib::Error::new(gio::IOErrorEnum::Failed, "tile task panicked")),
        }
    });
}

/// On-disk tile path; hashing the URL template keeps cache entries from
/// different tile URL revisions and styles apart.
fn vector_tile_path(cache_dir: &Path, url_template: &str, x: i32, y: i32, z: i32) -> PathBuf {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    url_template.hash(&mut hasher);
    cache_dir.join(format!("{:016x}_{z}_{x}_{y}.pbf", hasher.finish()))
}

fn fetch_vector_tile(url_template: &str, cache_dir: &Path, x: i32, y: i32, z: i32) -> Result<Vec<u8>, String> {
    // Placeholder sources have no URL yet; a failed tile keeps the background.
    if url_template.is_empty() { return Err("tile: style not loaded yet".into()); }
    let path = vector_tile_path(cache_dir, url_template, x, y, z);
    let fresh = std::fs::metadata(&path).ok()
        .and_then(|meta| meta.modified().ok())
        .and_then(|modified| modified.elapsed().ok())
        .is_some_and(|age| age.as_secs() < crate::cache::TILE_MAX_AGE_SECS as u64);
    if fresh {
        if let Ok(bytes) = std::fs::read(&path) {
            return Ok(bytes);
        }
    }
    let url = url_template
        .replace("{z}", &z.to_string())
        .replace("{x}", &x.to_string())
        .replace("{y}", &y.to_string());
    let bytes = fetch_http(&url, TILE_BODY_LIMIT)?;
    // Never cache error pages; they would poison the cache for a week.
    if bytes.first().is_some_and(|&byte| byte == b'<' || byte == b'{') {
        return Err("tile: not vector data".into());
    }
    let _ = crate::cache::write_atomic(&path, &bytes);
    Ok(bytes)
}

fn cache_file(cache_dir: &Path, url: &str, extension: &str) -> PathBuf {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut hasher);
    cache_dir.join(format!("ofm_{:016x}.{extension}", hasher.finish()))
}

fn fetch_http(url: &str, body_limit: u64) -> Result<Vec<u8>, String> {
    let mut resp = crate::api::http_agent()
        .get(url)
        .config()
        .timeout_global(Some(Duration::from_secs(15)))
        .build()
        .call()
        .map_err(|e| format!("fetch {url}: {e}"))?;
    resp.body_mut()
        .with_config()
        .limit(body_limit)
        .read_to_vec()
        .map_err(|e| format!("fetch {url}: {e}"))
}

/// Read a cached resource file if fresh, otherwise download and cache it,
/// falling back to a stale copy when offline.
fn fetch_cached(
    url: &str, cache_dir: &Path, extension: &str, max_age_secs: u64, body_limit: u64,
) -> Result<Vec<u8>, String> {
    let path = cache_file(cache_dir, url, extension);
    let fresh = std::fs::metadata(&path).ok()
        .and_then(|meta| meta.modified().ok())
        .and_then(|modified| modified.elapsed().ok())
        .is_some_and(|age| age.as_secs() < max_age_secs);
    if fresh {
        if let Ok(bytes) = std::fs::read(&path) {
            return Ok(bytes);
        }
    }
    match fetch_http(url, body_limit) {
        Ok(bytes) => {
            let _ = crate::cache::write_atomic(&path, &bytes);
            Ok(bytes)
        }
        // A stale copy still draws a map while the network is down.
        Err(error) => std::fs::read(&path).map_err(|_| error),
    }
}

pub(super) struct SpritePage {
    pub(super) json: String,
    pub(super) png: Vec<u8>,
    pub(super) scale: f64,
}

pub(super) struct PreparedStyle {
    pub(super) style_json: String,
    pub(super) source_name: String,
    pub(super) tile_url: String,
    pub(super) minzoom: u32,
    pub(super) maxzoom: u32,
    pub(super) sprite_base: Option<String>,
    pub(super) sprites: Vec<SpritePage>,
}

fn style_url(dark: bool) -> &'static str {
    if dark { STYLE_FIORD_URL } else { STYLE_BRIGHT_URL }
}

pub(super) fn load_style(cache_dir: &Path, dark: bool) -> Result<PreparedStyle, String> {
    let style = fetch_cached(style_url(dark), cache_dir, "json", STYLE_MAX_AGE_SECS, STYLE_BODY_LIMIT)?;
    let tilejson = fetch_cached(TILEJSON_URL, cache_dir, "tilejson", STYLE_MAX_AGE_SECS, STYLE_BODY_LIMIT)?;
    let style = std::str::from_utf8(&style).map_err(|e| format!("style: {e}"))?;
    let tilejson = std::str::from_utf8(&tilejson).map_err(|e| format!("tilejson: {e}"))?;
    let mut prepared = sanitize_openfreemap_style(style, tilejson)?;
    if let Some(base) = prepared.sprite_base.clone() {
        for (suffix, scale) in [("", 1.0), ("@2x", 2.0)] {
            let json_url = format!("{base}{suffix}.json");
            let png_url = format!("{base}{suffix}.png");
            let json = fetch_cached(&json_url, cache_dir, "json", SPRITE_MAX_AGE_SECS, SPRITE_BODY_LIMIT);
            let png = fetch_cached(&png_url, cache_dir, "png", SPRITE_MAX_AGE_SECS, SPRITE_BODY_LIMIT);
            // Icons are best-effort: a style without POI sprites still works.
            if let (Ok(json), Ok(png)) = (json, png) {
                if let Ok(json) = String::from_utf8(json) {
                    prepared.sprites.push(SpritePage { json, png, scale });
                }
            }
        }
    }
    Ok(prepared)
}

/// libshumate 1.7 accepts only one vector source with inline tile URLs, no
/// hidden layers and no arguments on `linear` interpolation. Trim the live
/// OpenFreeMap style to exactly that subset.
fn sanitize_openfreemap_style(style_json: &str, tilejson: &str) -> Result<PreparedStyle, String> {
    let mut style: serde_json::Value = serde_json::from_str(style_json)
        .map_err(|e| format!("style json: {e}"))?;
    let tilejson: serde_json::Value = serde_json::from_str(tilejson)
        .map_err(|e| format!("tilejson: {e}"))?;

    let tile_url = tilejson.get("tiles")
        .and_then(|tiles| tiles.as_array())
        .and_then(|tiles| tiles.first())
        .and_then(|tile| tile.as_str())
        .ok_or("tilejson has no tile URL")?
        .to_string();
    let minzoom = tilejson.get("minzoom").and_then(|z| z.as_u64()).unwrap_or(0) as u32;
    let maxzoom = tilejson.get("maxzoom").and_then(|z| z.as_u64()).unwrap_or(14) as u32;

    let source_name = {
        let sources = style.get("sources").and_then(|sources| sources.as_object())
            .ok_or("style has no sources")?;
        sources.iter()
            .find(|(name, source)| {
                *name == "openmaptiles"
                    && source.get("type").and_then(|kind| kind.as_str()) == Some("vector")
            })
            .or_else(|| sources.iter().find(|(_, source)| {
                source.get("type").and_then(|kind| kind.as_str()) == Some("vector")
            }))
            .map(|(name, _)| name.clone())
            .ok_or("style has no vector source")?
    };
    let sprite_base = style.get("sprite").and_then(|sprite| sprite.as_str()).map(str::to_string);

    let mut sources = serde_json::Map::new();
    sources.insert(source_name.clone(), serde_json::json!({
        "type": "vector",
        "tiles": [tile_url],
        "minzoom": minzoom,
        "maxzoom": maxzoom,
    }));
    style["sources"] = serde_json::Value::Object(sources);

    let layers = style.get_mut("layers").and_then(|layers| layers.as_array_mut())
        .ok_or("style has no layers")?;
    layers.retain(|layer| {
        let hidden = layer.get("layout")
            .and_then(|layout| layout.get("visibility"))
            .and_then(|visibility| visibility.as_str()) == Some("none");
        let foreign_source = layer.get("source").and_then(|source| source.as_str())
            .is_some_and(|source| source != source_name);
        !hidden && !foreign_source && matches!(
            layer.get("type").and_then(|kind| kind.as_str()),
            Some("background" | "fill" | "line" | "symbol")
        )
    });
    for layer in layers.iter_mut() {
        for key in ["filter", "paint", "layout"] {
            if let Some(value) = layer.get_mut(key) {
                fix_interpolate(value);
            }
        }
    }

    let style_json = serde_json::to_string(&style).map_err(|e| format!("style json: {e}"))?;
    Ok(PreparedStyle { style_json, source_name, tile_url, minzoom, maxzoom, sprite_base, sprites: Vec::new() })
}

/// Recursively rewrite `["linear", ...]` specs to the one-element form
/// libshumate 1.7 accepts.
fn fix_interpolate(value: &mut serde_json::Value) {
    if let Some(array) = value.as_array_mut() {
        if array.first().and_then(|value| value.as_str()) == Some("interpolate") {
            if let Some(spec) = array.get_mut(1).and_then(|spec| spec.as_array_mut()) {
                if spec.first().and_then(|value| value.as_str()) == Some("linear") && spec.len() > 1 {
                    spec.truncate(1);
                }
            }
        }
        for child in array.iter_mut() {
            fix_interpolate(child);
        }
    } else if let Some(object) = value.as_object_mut() {
        for child in object.values_mut() {
            fix_interpolate(child);
        }
    }
}

fn placeholder_style(dark: bool) -> String {
    let background = if dark { "#45516e" } else { "#f8f4f0" };
    format!(
        r#"{{"version":8,"sources":{{"openmaptiles":{{"type":"vector","tiles":["https://tiles.openfreemap.org/planet/{{z}}/{{x}}/{{y}}.pbf"],"minzoom":0,"maxzoom":14}}}},"layers":[{{"id":"background","type":"background","paint":{{"background-color":"{background}"}}}}]}}"#
    )
}

pub(super) fn placeholder_renderer(dark: bool, source: &VectorTileSource) -> Result<shumate::VectorRenderer, glib::Error> {
    let renderer = shumate::VectorRenderer::new("regenschirm-basemap-placeholder", &placeholder_style(dark))?;
    renderer.set_data_source("openmaptiles", source);
    Ok(renderer)
}

// ---------------- Direct radar viewport renderer ----------------

/// Cache key for the viewport projection: widget size, camera, tile size and
/// radar grid geometry. Floats are stored as raw bits so comparison is exact.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct LutKey {
    pub(super) w: i32,
    pub(super) h: i32,
    pub(super) lat: u64,
    pub(super) lon: u64,
    pub(super) zoom: u64,
    pub(super) rot: u64,
    pub(super) tile_size: u64,
    pub(super) top: i32,
    pub(super) left: i32,
    pub(super) grid_w: usize,
    pub(super) grid_h: usize,
}

/// Memoized projection output for the radar overlay: `lut` maps grid cells to
/// the viewport, `surface` is the painted grid frame, and `overlay_surface`
/// caches pre-projected PNG overlays (legacy/non-DWD providers).
#[derive(Default)]
pub(super) struct RadarRenderCache {
    pub(super) lut_key: Option<LutKey>,
    pub(super) lut: Option<radar::ViewportLut>,
    pub(super) surface_key: Option<(usize, u64)>,
    pub(super) surface: Option<gtk::cairo::ImageSurface>,
    pub(super) overlay_key: Option<(usize, u64, u32, u32, u64, u64, u64, u64, u64)>,
    pub(super) overlay_surface: Option<gtk::cairo::ImageSurface>,
}

impl RadarRenderCache {
    pub(super) fn clear(&mut self) {
        self.lut_key = None;
        self.lut = None;
        self.surface_key = None;
        self.surface = None;
        self.overlay_key = None;
        self.overlay_surface = None;
    }
}

/// Rendered satellite/map-layer surface for the current layer generation and
/// viewport.
#[derive(Default)]
pub(super) struct MapLayerCache {
    pub(super) key: Option<(u64, u32, u32, u64, u64, u64, u64, u64)>,
    pub(super) surface: Option<gtk::cairo::ImageSurface>,
}

impl MapLayerCache {
    pub(super) fn clear(&mut self) {
        self.key = None;
        self.surface = None;
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    const TILEJSON: &str = r#"{"tiles":["https://tiles.openfreemap.org/planet/20260101_000000_pt/{z}/{x}/{y}.pbf"],"minzoom":0,"maxzoom":14}"#;

    #[test]
    fn tile_cache_key_includes_url_template() {
        let dir = Path::new("/tmp/tiles");
        let a = "https://tiles.openfreemap.org/planet/a/{z}/{x}/{y}.pbf";
        let b = "https://tiles.openfreemap.org/planet/b/{z}/{x}/{y}.pbf";
        assert_eq!(vector_tile_path(dir, a, 1, 2, 3), vector_tile_path(dir, a, 1, 2, 3));
        assert_ne!(vector_tile_path(dir, a, 1, 2, 3), vector_tile_path(dir, b, 1, 2, 3));
        assert!(vector_tile_path(dir, a, 1, 2, 3).to_string_lossy().ends_with("_3_1_2.pbf"));
    }

    #[test]
    fn style_is_reduced_to_one_vector_source() {
        let style = r##"{
            "version": 8,
            "sources": {
                "ne2_shaded": {"type": "raster", "tiles": ["https://example.test/{z}/{x}/{y}.png"]},
                "openmaptiles": {"type": "vector", "url": "https://tiles.openfreemap.org/planet"}
            },
            "sprite": "https://tiles.openfreemap.org/sprites/ofm_f384/ofm",
            "layers": [
                {"id": "background", "type": "background", "paint": {"background-color": "#fff"}},
                {"id": "water", "type": "fill", "source": "openmaptiles", "source-layer": "water"},
                {"id": "highway_ref", "type": "symbol", "source": "openmaptiles", "layout": {"visibility": "none"}},
                {"id": "glacier", "type": "fill", "source": "ne2_shaded"}
            ]
        }"##;
        let prepared = sanitize_openfreemap_style(style, TILEJSON).unwrap();
        assert_eq!(prepared.source_name, "openmaptiles");
        assert_eq!(prepared.minzoom, 0);
        assert_eq!(prepared.maxzoom, 14);
        assert_eq!(
            prepared.sprite_base.as_deref(),
            Some("https://tiles.openfreemap.org/sprites/ofm_f384/ofm")
        );
        let parsed: serde_json::Value = serde_json::from_str(&prepared.style_json).unwrap();
        let sources = parsed["sources"].as_object().unwrap();
        assert_eq!(sources.len(), 1);
        assert!(sources["openmaptiles"].get("url").is_none());
        assert_eq!(
            sources["openmaptiles"]["tiles"][0],
            "https://tiles.openfreemap.org/planet/20260101_000000_pt/{z}/{x}/{y}.pbf"
        );
        let ids: Vec<&str> = parsed["layers"].as_array().unwrap().iter()
            .map(|layer| layer["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, vec!["background", "water"]);
    }

    #[test]
    fn style_linear_interpolation_is_repaired() {
        let style = r#"{
            "version": 8,
            "sources": {"openmaptiles": {"type": "vector", "url": "x"}},
            "layers": [{
                "id": "boundary_3", "type": "line", "source": "openmaptiles",
                "paint": {"line-width": ["interpolate", ["linear", 1], ["zoom"], 7, 1, 11, 2]}
            }]
        }"#;
        let prepared = sanitize_openfreemap_style(style, TILEJSON).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&prepared.style_json).unwrap();
        assert_eq!(
            parsed["layers"][0]["paint"]["line-width"][1],
            serde_json::json!(["linear"])
        );
        assert_eq!(parsed["layers"][0]["paint"]["line-width"][2], serde_json::json!(["zoom"]));
    }
}
