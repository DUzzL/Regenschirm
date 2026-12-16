//! GNOME Shell search provider (`org.gnome.Shell.SearchProvider2`).
//!
//! Runs as a lightweight D-Bus service (`regenschirm --search-provider`) and
//! returns saved places plus the current place with temperature, condition and
//! rain nowcast. Selecting a result opens the app.

use crate::settings::Settings;
use gio::prelude::*;
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const BUS_NAME: &str = "io.github.bartkrauler.Regenschirm.SearchProvider";
pub const OBJECT_PATH: &str = "/io/github/bartkrauler/Regenschirm/SearchProvider";
pub const INTERFACE: &str = "org.gnome.Shell.SearchProvider2";

const INTERFACE_XML: &str = r#"<node>
  <interface name="org.gnome.Shell.SearchProvider2">
    <method name="GetInitialResultSet">
      <arg type="as" name="terms" direction="in" />
      <arg type="as" name="results" direction="out" />
    </method>
    <method name="GetSubsearchResultSet">
      <arg type="as" name="previous_results" direction="in" />
      <arg type="as" name="terms" direction="in" />
      <arg type="as" name="results" direction="out" />
    </method>
    <method name="GetResultMetas">
      <arg type="as" name="identifiers" direction="in" />
      <arg type="aa{sv}" name="metas" direction="out" />
    </method>
    <method name="ActivateResult">
      <arg type="s" name="identifier" direction="in" />
      <arg type="as" name="terms" direction="in" />
      <arg type="u" name="timestamp" direction="in" />
    </method>
    <method name="LaunchSearch">
      <arg type="as" name="terms" direction="in" />
      <arg type="u" name="timestamp" direction="in" />
    </method>
  </interface>
</node>"#;

const KEYWORDS: &[&str] = &[
    "weather", "wetter", "regenschirm", "meteo", "forecast", "vorhersage", "pogoda",
    "sää", "sade", "väder", "vær", "vejr", "tiempo", "previsions",
    "prognoza",
];

#[derive(Debug, Clone, PartialEq)]
struct Candidate {
    name: String,
    lat: f64,
    lon: f64,
}

fn fold(s: &str) -> String {
    let mut out = String::new();
    for ch in s.to_lowercase().chars() {
        match ch {
            'ä' | 'á' | 'à' | 'â' | 'ã' | 'å' | 'ą' | 'ā' | 'ă' => out.push('a'),
            'ö' | 'ó' | 'ò' | 'ô' | 'õ' | 'ø' | 'ő' | 'ō' | 'ŏ' => out.push('o'),
            'ü' | 'ú' | 'ù' | 'û' | 'ū' | 'ů' | 'ű' | 'ų' => out.push('u'),
            'é' | 'è' | 'ê' | 'ë' | 'ę' | 'ě' | 'ē' | 'ė' | 'ĕ' => out.push('e'),
            'í' | 'ì' | 'î' | 'ï' | 'ī' | 'į' | 'ı' => out.push('i'),
            'ç' | 'ć' | 'č' | 'ĉ' | 'ċ' => out.push('c'),
            'ñ' | 'ń' | 'ň' | 'ņ' => out.push('n'),
            'ś' | 'š' | 'ş' | 'ŝ' | 'ș' => out.push('s'),
            'ź' | 'ż' | 'ž' => out.push('z'),
            'ř' | 'ŕ' | 'ŗ' => out.push('r'),
            'ď' | 'đ' | 'ð' => out.push('d'),
            'ť' | 'ţ' | 'ț' => out.push('t'),
            'ľ' | 'ļ' | 'ĺ' => out.push('l'),
            'ý' | 'ÿ' | 'ŷ' => out.push('y'),
            'ğ' | 'ģ' | 'ġ' => out.push('g'),
            'æ' => out.push_str("ae"),
            'œ' => out.push_str("oe"),
            'ß' => out.push_str("ss"),
            'ł' => out.push('l'),
            // Combining marks left behind by decomposition (e.g. İ -> i + U+0307).
            '\u{0300}'..='\u{036F}' => {}
            _ => out.push(ch),
        }
    }
    out
}

fn is_keyword(term: &str) -> bool {
    KEYWORDS.iter().any(|keyword| fold(keyword) == term)
}

fn result_id(c: &Candidate) -> String {
    format!("{:.4}|{:.4}|{}", c.lat, c.lon, c.name)
}

fn parse_result_id(id: &str) -> Option<(f64, f64, String)> {
    let mut parts = id.splitn(3, '|');
    let lat: f64 = parts.next()?.parse().ok()?;
    let lon: f64 = parts.next()?.parse().ok()?;
    // D-Bus callers can send any id; never fetch or cache for NaN/out-of-range.
    regenschirm_core::location::validate(lat, lon).ok()?;
    let name = parts.next()?.to_string();
    Some((lat, lon, name))
}

fn read_widget_config() -> Option<crate::widget::WidgetConfig> {
    let text = std::fs::read_to_string(crate::widget::config_path()).ok()?;
    serde_json::from_str(&text).ok()
}

fn candidates(settings: &Settings) -> Vec<Candidate> {
    let show_state = settings.boolean("show-state");
    let show_country = settings.boolean("show-country");
    let fmt = |raw: &str| {
        regenschirm_core::location::format_place(raw, None, None, show_state, show_country)
    };
    let mut out: Vec<Candidate> = Vec::new();
    if settings.string("location-mode") == "city" {
        let raw = settings.string("city-name");
        if !raw.is_empty() {
            out.push(Candidate {
                name: fmt(&raw),
                lat: settings.double("city-lat"),
                lon: settings.double("city-lon"),
            });
        }
    } else if let Some(cfg) = read_widget_config() {
        if let (Some(lat), Some(lon)) = (cfg.lat, cfg.lon) {
            let name = cfg
                .place
                .filter(|p| !p.is_empty())
                .unwrap_or_else(|| crate::i18n::tr("My location"));
            out.push(Candidate { name, lat, lon });
        }
    }
    for place in regenschirm_core::location::parse_saved(&settings.string("saved-locations")) {
        if out
            .iter()
            .any(|c| (c.lat - place.lat).abs() < 0.01 && (c.lon - place.lon).abs() < 0.01)
        {
            continue;
        }
        out.push(Candidate { name: fmt(&place.name), lat: place.lat, lon: place.lon });
    }
    out
}

fn search_candidates(candidates: &[Candidate], terms: &[String]) -> Vec<Candidate> {
    let folded: Vec<String> = terms.iter().map(|t| fold(t)).filter(|t| !t.is_empty()).collect();
    if folded.is_empty() {
        return Vec::new();
    }
    let name_terms: Vec<&String> = folded.iter().filter(|t| !is_keyword(t)).collect();
    if name_terms.is_empty() {
        if folded.iter().any(|t| is_keyword(t)) {
            return candidates.iter().take(1).cloned().collect();
        }
        return Vec::new();
    }
    candidates
        .iter()
        .filter(|c| {
            let name = fold(&c.name);
            name_terms.iter().all(|t| name.contains(t.as_str()))
        })
        .take(3)
        .cloned()
        .collect()
}

fn search_ids(candidates: &[Candidate], terms: &[String]) -> Vec<String> {
    search_candidates(candidates, terms).iter().map(result_id).collect()
}

fn subsearch_ids(
    candidates: &[Candidate],
    previous: &[String],
    terms: &[String],
) -> Vec<String> {
    let allowed = search_ids(candidates, terms);
    previous
        .iter()
        .filter(|id| allowed.contains(id))
        .cloned()
        .collect()
}

fn meta_text(current: Option<&regenschirm_core::api::CurrentWeather>, nowcast: Option<&str>, units: &crate::units::Units) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(w) = current {
        if let Some(t) = w.temperature {
            parts.push(units.temperature(t));
        }
        if w.condition.is_some() {
            parts.push(regenschirm_core::viewmodel::condition_text(w.condition.as_deref()));
        }
    }
    if let Some(text) = nowcast {
        parts.push(text.to_string());
    }
    parts.join(" · ")
}

fn supports_nowcast(lat: f64, lon: f64) -> bool {
    matches!(
        regenschirm_core::provider::resolve(lat, lon),
        regenschirm_core::provider::ProviderId::Dwd
            | regenschirm_core::provider::ProviderId::GeoSphere
            | regenschirm_core::provider::ProviderId::MetNo
            | regenschirm_core::provider::ProviderId::Eccc
    )
}

type MetaCache = HashMap<(i32, i32), (Instant, String)>;
type NowcastCache = HashMap<(i32, i32), (Instant, Option<String>)>;

static META_CACHE: OnceLock<Mutex<MetaCache>> = OnceLock::new();
static NOWCAST_CACHE: OnceLock<Mutex<NowcastCache>> = OnceLock::new();

fn place_key(lat: f64, lon: f64) -> (i32, i32) {
    ((lat * 100.0).round() as i32, (lon * 100.0).round() as i32)
}

fn local_tz() -> String {
    let id = glib::TimeZone::local().identifier().to_string();
    if id.is_empty() { "Etc/UTC".to_string() } else { id }
}

fn fresh_meta(lat: f64, lon: f64, units: crate::units::Units, tz: &str, coverage: &str) -> String {
    let cache = crate::cache::instance();
    let current = match cache.load::<regenschirm_core::api::CurrentResponse>(
        "current",
        lat,
        lon,
        30 * 60,
    ) {
        Some((cur, _)) => Some(cur),
        None => {
            let started = std::time::SystemTime::now();
            let fetched = regenschirm_core::api::current_weather(lat, lon, tz).ok();
            if let Some(c) = &fetched {
                // A newer entry may have landed while we fetched (e.g. the GUI).
                let newer = cache.load::<regenschirm_core::api::CurrentResponse>(
                    "current", lat, lon, 30 * 60,
                ).is_some_and(|(_, saved)| saved > started);
                if !newer {
                    cache.save("current", lat, lon, c);
                }
            }
            fetched
        }
    };
    let key = place_key(lat, lon);
    let nowcast = if supports_nowcast(lat, lon) {
        let cell = NOWCAST_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        let cached = cell
            .lock()
            .unwrap()
            .get(&key)
            .filter(|(at, _)| at.elapsed() < Duration::from_secs(300))
            .map(|(_, text)| text.clone());
        match cached {
            Some(text) => text,
            None => {
                let raw = regenschirm_core::provider::rain_nowcast(
                    lat,
                    lon,
                    tz,
                    chrono::Utc::now(),
                    coverage,
                )
                .ok()
                .flatten();
                let text = raw
                    .as_ref()
                    .and_then(|nc| regenschirm_core::viewmodel::nowcast_text(Some(nc), &units));
                let mut map = cell.lock().unwrap();
                map.retain(|_, (at, _)| at.elapsed() < Duration::from_secs(300));
                map.insert(key, (Instant::now(), text.clone()));
                text
            }
        }
    } else {
        None
    };
    meta_text(current.as_ref().map(|c| &c.weather), nowcast.as_deref(), &units)
}

fn cached_meta(lat: f64, lon: f64, units: &crate::units::Units) -> String {
    let current = crate::cache::instance()
        .load::<regenschirm_core::api::CurrentResponse>("current", lat, lon, 24 * 3600)
        .map(|(c, _)| c);
    let nowcast = NOWCAST_CACHE
        .get()
        .and_then(|cell| cell.lock().ok()?.get(&place_key(lat, lon)).cloned())
        .and_then(|(at, text)| (at.elapsed() < Duration::from_secs(300)).then_some(text).flatten());
    meta_text(current.as_ref().map(|c| &c.weather), nowcast.as_deref(), units)
}

fn description_for(lat: f64, lon: f64, units: &crate::units::Units, coverage: &str) -> String {
    let key = place_key(lat, lon);
    let cell = META_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some((at, text)) = cell.lock().unwrap().get(&key) {
        if at.elapsed() < Duration::from_secs(300) {
            return text.clone();
        }
    }
    // A timed-out fetch keeps running for up to 25 s; never pile up more
    // detached threads for the same place while one is in flight.
    let inflight = INFLIGHT.get_or_init(|| Mutex::new(HashSet::new()));
    if let Ok(mut set) = inflight.lock() {
        if !set.insert(key) {
            return cached_meta(lat, lon, units);
        }
    }
    let tz = local_tz();
    let units_copy = *units;
    let coverage = coverage.to_string();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _guard = InflightGuard { key, set: inflight };
        let _ = tx.send(fresh_meta(lat, lon, units_copy, &tz, &coverage));
    });
    let text = match rx.recv_timeout(Duration::from_millis(2500)) {
        Ok(text) => text,
        // On timeout return the disk fallback uncached: the detached fetch may
        // still land fresh data in the cache seconds later.
        Err(_) => return cached_meta(lat, lon, units),
    };
    let mut map = cell.lock().unwrap();
    map.retain(|_, (at, _)| at.elapsed() < Duration::from_secs(300));
    map.insert(key, (Instant::now(), text.clone()));
    text
}

static INFLIGHT: OnceLock<Mutex<HashSet<(i32, i32)>>> = OnceLock::new();

struct InflightGuard {
    key: (i32, i32),
    set: &'static Mutex<HashSet<(i32, i32)>>,
}

impl Drop for InflightGuard {
    fn drop(&mut self) {
        if let Ok(mut set) = self.set.lock() {
            set.remove(&self.key);
        }
    }
}

fn meta_for(id: &str, units: &crate::units::Units, coverage: &str) -> glib::VariantDict {
    let dict = glib::VariantDict::default();
    dict.insert("id", id.to_string());
    match parse_result_id(id) {
        Some((lat, lon, name)) => {
            dict.insert("name", name);
            let desc = description_for(lat, lon, units, coverage);
            if !desc.is_empty() {
                dict.insert("description", desc);
            }
        }
        None => {
            dict.insert("name", id.to_string());
        }
    }
    dict
}

fn launch_app() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).spawn();
    }
}

fn string_array(params: &glib::Variant, index: usize) -> Vec<String> {
    params
        .child_value(index)
        .get::<Vec<String>>()
        .unwrap_or_default()
}

fn handle_method(
    method: &str,
    params: &glib::Variant,
    invocation: gio::DBusMethodInvocation,
) {
    let settings = Settings::new();
    match method {
        "GetInitialResultSet" => {
            let terms = string_array(params, 0);
            let ids = search_ids(&candidates(&settings), &terms);
            invocation.return_value(Some(&(ids,).to_variant()));
        }
        "GetSubsearchResultSet" => {
            let previous = string_array(params, 0);
            let terms = string_array(params, 1);
            let ids = subsearch_ids(&candidates(&settings), &previous, &terms);
            invocation.return_value(Some(&(ids,).to_variant()));
        }
        "GetResultMetas" => {
            // Network lookups and the units/clock-format portal read run on a
            // worker thread; a cold cache or slow portal never blocks D-Bus.
            let identifiers: Vec<String> = string_array(params, 0).into_iter().take(20).collect();
            let coverage = settings.string("radar-coverage");
            glib::MainContext::default().spawn_local(async move {
                let value = gio::spawn_blocking(move || {
                    let settings = Settings::new();
                    let units = crate::units::from_settings(&settings);
                    // GNOME Shell's D-Bus timeout is 25 s; cap the whole batch
                    // instead of waiting 2.5 s per identifier.
                    let deadline = Instant::now() + Duration::from_millis(3000);
                    let metas: Vec<glib::VariantDict> = identifiers
                        .iter()
                        .map(|id| {
                            if Instant::now() < deadline {
                                meta_for(id, &units, &coverage)
                            } else {
                                let dict = glib::VariantDict::default();
                                dict.insert("id", id.to_string());
                                if let Some((_, _, name)) = parse_result_id(id) {
                                    dict.insert("name", name);
                                }
                                dict
                            }
                        })
                        .collect();
                    (metas,).to_variant()
                })
                .await
                .unwrap_or_else(|_| (Vec::<glib::VariantDict>::new(),).to_variant());
                invocation.return_value(Some(&value));
            });
        }
        "ActivateResult" | "LaunchSearch" => {
            launch_app();
            invocation.return_value(None);
        }
        _ => {
            invocation.return_dbus_error(
                "org.freedesktop.DBus.Error.UnknownMethod",
                "unknown search provider method",
            );
        }
    }
}

fn register(conn: &gio::DBusConnection) -> Result<gio::RegistrationId, glib::Error> {
    let node = gio::DBusNodeInfo::for_xml(INTERFACE_XML)?;
    let interface = node
        .lookup_interface(INTERFACE)
        .ok_or_else(|| glib::Error::new(gio::IOErrorEnum::Failed, "interface missing"))?;
    conn.register_object(OBJECT_PATH, &interface)
        .method_call(|_conn, _sender, _path, _iface, method, params, invocation| {
            handle_method(method, &params, invocation);
        })
        .build()
}

/// Runs the D-Bus search provider until the bus name is lost.
pub fn run() -> glib::ExitCode {
    let conn = match gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) {
        Ok(conn) => conn,
        Err(error) => {
            eprintln!("regenschirm: search provider could not connect to D-Bus: {error}");
            return glib::ExitCode::FAILURE;
        }
    };
    if let Err(error) = register(&conn) {
        eprintln!("regenschirm: could not register search provider: {error}");
        return glib::ExitCode::FAILURE;
    }
    let main_loop = glib::MainLoop::new(None, false);
    let loop_lost = main_loop.clone();
    let _owner = gio::bus_own_name_on_connection(
        &conn,
        BUS_NAME,
        gio::BusNameOwnerFlags::NONE,
        |_, _| {},
        move |_, _| loop_lost.quit(),
    );
    main_loop.run();
    glib::ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_candidates() -> Vec<Candidate> {
        vec![
            Candidate { name: "Berlin".into(), lat: 52.52, lon: 13.405 },
            Candidate { name: "München".into(), lat: 48.137, lon: 11.576 },
            Candidate { name: "Wien".into(), lat: 48.208, lon: 16.373 },
        ]
    }

    #[test]
    fn search_matches_names_accent_folded_and_limits_to_three() {
        let c = sample_candidates();
        let terms = |s: &str| vec![s.to_string()];
        assert_eq!(search_ids(&c, &terms("ber")).len(), 1);
        assert_eq!(search_ids(&c, &terms("munchen")).len(), 1);
        assert_eq!(search_ids(&c, &terms("MÜNCHEN")).len(), 1);
        assert_eq!(search_ids(&c, &terms("wien")).len(), 1);
        assert!(search_ids(&c, &terms("zzz")).is_empty());
        // Keyword returns the current (first) place; combined terms still filter.
        let weather_ids = search_ids(&c, &terms("weather"));
        assert_eq!(weather_ids, vec![result_id(&c[0])]);
        assert_eq!(search_ids(&c, &vec!["berlin".into(), "weather".into()]), vec![result_id(&c[0])]);
        // Accented keywords are folded like the search terms.
        for keyword in ["sää", "väder", "vær", "prévisions"] {
            assert_eq!(search_ids(&c, &terms(keyword)), vec![result_id(&c[0])], "{keyword}");
        }
        let more = vec![
            Candidate { name: "København".into(), lat: 55.676, lon: 12.568 },
            Candidate { name: "Gdańsk".into(), lat: 54.352, lon: 18.646 },
            Candidate { name: "Łódź".into(), lat: 51.759, lon: 19.457 },
        ];
        assert_eq!(search_ids(&more, &terms("kobenhavn")), vec![result_id(&more[0])]);
        assert_eq!(search_ids(&more, &terms("gdansk")), vec![result_id(&more[1])]);
        assert_eq!(search_ids(&more, &terms("lodz")), vec![result_id(&more[2])]);
        let east = vec![
            Candidate { name: "Český Krumlov".into(), lat: 48.812, lon: 14.317 },
            Candidate { name: "Žilina".into(), lat: 49.223, lon: 18.739 },
            Candidate { name: "İstanbul".into(), lat: 41.008, lon: 28.978 },
            Candidate { name: "Győr".into(), lat: 47.687, lon: 17.650 },
        ];
        assert_eq!(search_ids(&east, &terms("cesky")), vec![result_id(&east[0])]);
        assert_eq!(search_ids(&east, &terms("zilina")), vec![result_id(&east[1])]);
        assert_eq!(search_ids(&east, &terms("istanbul")), vec![result_id(&east[2])]);
        assert_eq!(search_ids(&east, &terms("gyor")), vec![result_id(&east[3])]);
    }

    #[test]
    fn result_id_round_trips_and_subsearch_only_narrows() {
        let c = sample_candidates();
        let id = result_id(&c[1]);
        let (lat, _lon, name) = parse_result_id(&id).unwrap();
        assert!((lat - 48.137).abs() < 0.001);
        assert_eq!(name, "München");
        // Ids from D-Bus callers with bad coordinates are rejected.
        assert!(parse_result_id("NaN|13.4|x").is_none());
        assert!(parse_result_id("52.5|999|x").is_none());
        assert!(parse_result_id("52.5|inf|x").is_none());
        let previous = vec![result_id(&c[0]), result_id(&c[1])];
        let sub = subsearch_ids(&c, &previous, &["ber".into()]);
        assert_eq!(sub, vec![result_id(&c[0])]);
        assert!(subsearch_ids(&c, &previous, &["wien".into()]).is_empty());
    }

    #[test]
    fn meta_description_combines_temperature_condition_and_nowcast() {
        let units = crate::units::Units::from_keys("c", "kmh", "hpa", "mm", "m", false, false);
        let current = regenschirm_core::api::CurrentWeather {
            timestamp: "2026-12-15T12:00:00+01:00".into(),
            source_id: None,
            icon: Some("rain".into()),
            condition: Some("rain".into()),
            temperature: Some(7.4),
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
        };
        let text = meta_text(Some(&current), Some("Raining · until about 15:10"), &units);
        assert!(text.contains("7.4 °C"), "{text}");
        assert!(text.contains("Rain"), "{text}");
        assert!(text.contains("until about 15:10"), "{text}");
        assert_eq!(meta_text(None, None, &units), "");
    }

    #[test]
    fn dbus_search_provider_answers_on_a_private_bus() {
        // Tests run before the Flatpak build installs the schema into /app;
        // use the build-script-staged schema and an in-memory GSettings store.
        if let Some(dir) = option_env!("REGENSCHIRM_DEV_SCHEMA_DIR") {
            unsafe {
                std::env::set_var("GSETTINGS_SCHEMA_DIR", dir);
                std::env::set_var("GSETTINGS_BACKEND", "memory");
            }
        }
        let bus = gio::TestDBus::new(gio::TestDBusFlags::empty());
        bus.up();
        let main_loop = glib::MainLoop::new(None, false);
        let server_loop = main_loop.clone();
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let server = std::thread::spawn(move || {
            let conn = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)
                .expect("server session bus");
            register(&conn).expect("register search provider");
            tx.send(conn.unique_name().expect("unique name").to_string()).unwrap();
            server_loop.run();
        });
        let destination = rx.recv_timeout(Duration::from_secs(5)).expect("server ready");
        let caller = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)
            .expect("caller session bus");
        let results = caller
            .call_sync(
                Some(&destination),
                OBJECT_PATH,
                INTERFACE,
                "GetInitialResultSet",
                Some(&(vec!["zzzz_no_match".to_string()],).to_variant()),
                None,
                gio::DBusCallFlags::NONE,
                5000,
                gio::Cancellable::NONE,
            )
            .expect("GetInitialResultSet reply");
        let ids: Vec<String> = results.child_value(0).get().unwrap_or_default();
        assert!(ids.is_empty());
        let metas = caller
            .call_sync(
                Some(&destination),
                OBJECT_PATH,
                INTERFACE,
                "GetResultMetas",
                Some(&(Vec::<String>::new(),).to_variant()),
                None,
                gio::DBusCallFlags::NONE,
                5000,
                gio::Cancellable::NONE,
            )
            .expect("GetResultMetas reply");
        let metas: Vec<glib::VariantDict> = metas.child_value(0).get().unwrap_or_default();
        assert!(metas.is_empty());
        let unknown = caller.call_sync(
            Some(&destination),
            OBJECT_PATH,
            INTERFACE,
            "NoSuchMethod",
            None,
            None,
            gio::DBusCallFlags::NONE,
            5000,
            gio::Cancellable::NONE,
        );
        assert!(unknown.is_err());
        drop(caller);
        main_loop.quit();
        server.join().unwrap();
        drop(main_loop);
        bus.down();
    }
}
