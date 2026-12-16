<p align="center">
  <img src="data/icons/hicolor/scalable/apps/io.github.bartkrauler.Regenschirm.svg" width="128" alt="Regenschirm icon">
</p>

# Regenschirm

A native, international weather app built on national meteorological services instead of one global API. Germany (Deutscher Wetterdienst, DWD) is the full-featured reference provider; Austria (GeoSphere Austria), Sweden (SMHI), Norway (MET Norway, incl. Svalbard), Denmark and Greenland (DMI), Finland (FMI), Switzerland (MeteoSwiss), Ireland (Met Éireann), Poland (IMGW-PIB), the USA and Puerto Rico (NOAA/NWS) and Canada (ECCC) each bring their own official forecasts, warnings and — where the service publishes them — radar feeds and station observations. Everywhere else, Open-Meteo provides the forecast, with official warnings from MeteoAlarm in most European countries. One shared Rust core serves Linux (GNOME / GTK4 & libadwaita), Android (Jetpack Compose / Material 3) and Wear OS (standalone). No API keys are required, and the Android and Wear OS apps use no Google Play Services, Firebase or Google Maps. Features a provider cannot honestly supply are hidden automatically — see [Availability by country](#availability-by-country) for what works where.

> **Not an official app.** Regenschirm is an independent project and is neither affiliated with nor endorsed by the national weather services mentioned in this README; it merely uses their publicly available weather data.

![Regenschirm on Linux showing current weather with rain nowcast, DWD warning, 48-hour forecast, 10-day outlook and interactive OpenFreeMap rain radar with warning polygons](screenshots/linux.png)

> This is a hobby project and was developed with AI assistance. Releases are distributed directly from this GitHub repository rather than through Flathub. Both facts are reasons why the project will not land on Flathub for now.

## Availability by country

The provider is chosen offline from the place's country (Natural Earth polygons, with a small coastline tolerance for harbour cities). ✓ means implemented for that provider, — means the section is hidden there. Frame ranges and horizons differ per service; the notes below the table explain the gaps.

| Country / region (provider) | Forecast¹ | Station observations² | Rain radar³ | Rain nowcast⁴ | Warnings⁵ | Civil alerts | Lightning / storm nowcast⁶ | Past weather | Text report | Pollen · Bioweather · Fire danger⁷ |
|---|---|---|---|---|---|---|---|---|---|---|
| Germany (DWD) | 10 days | ✓ | ✓ −2 h … +2 h, 5 min | ✓ | ✓ + polygons | ✓ NINA | ✓ map + nowcast | ✓ | ✓ VHDL01 | ✓ · ✓ · ✓ |
| Austria (GeoSphere) | ~3 days · 10 (default) | ✓ TAWES | — | ✓ INCA | ✓ + polygons | — | — | ✓ SPARTACUS | — | — · — · — |
| Sweden (SMHI) | 10 days | ✓ METOBS | ✓ past only | — | ✓ + polygons | ✓ VMA | — | — | — | — · — · ✓ FWIF |
| Norway incl. Svalbard (MET Norway) | 9 days | — model only | — | ✓ Nowcast API | ✓ + polygons | — | — | — | — | — · — · — |
| Denmark & Greenland (DMI) | ~3 days · 10 (default) | ✓ MetObs | — | — | ✓ MeteoAlarm (DK) | — | ✓ map + nowcast | ✓ ClimateData | — | — · — · — |
| Finland (FMI) | 10 days | ✓ | — | — | ✓ CAP + polygons | — | ✓ map + nowcast | ✓ | — | — · — · — |
| USA & Puerto Rico (NOAA/NWS) | 7 days | ✓ | ✓ past ~2 h, 10 min | — | ✓ + polygons | ✓ CAP civil | — | ✓ ERA5 archive⁸ | ✓ Area Forecast Discussion | — · — · — |
| Canada (ECCC) | 7 days | ✓ Citypage | ✓ −2 h … +1 h, 6 min | ✓ radar +1 h | ✓ + polygons | — | — | ✓ climate-daily | ✓ Citypage texts | — · — · — |
| Switzerland (MeteoSwiss) | 9 days + hourly ICON-CH1 (Open-Meteo)¹ | ✓ SwissMetNet | — | — | ✓ MeteoAlarm + polygons | — | — | ✓ SwissMetNet | — | ✓ · — · — |
| Ireland (Met Éireann) | 10 days | ✓ stations | — | — | ✓ + polygons | — | — | — | ✓ National forecast | — · — · — |
| Poland (IMGW-PIB) | 10 days (Open-Meteo)¹ | ✓ Synop | — | — | ✓ list-only | — | — | — | — | — · — · — |
| Everywhere else (Open-Meteo fallback) | 10 days | — model only | — | — | ✓ MeteoAlarm (Europe) | — | — | ✓ ERA5 archive | — | — · — · — |

Three cross-provider extras work in every row and are credited in the sources footer: **aurora** (NOAA SWPC OVATION probability + 3-day Kp forecast, scored with darkness and cloud cover where reported; the contextual tile appears only when the score is relevant), the opt-in **confidence band** in the 48-hour chart (Open-Meteo Ensemble API; MeteoSwiss daily rows additionally show their native 10–90 % precipitation range) and the **1991–2020 climate normal** context line under the hero (Open-Meteo archive, fetched lazily once per place and cached immutably).

¹ Provider horizon. The 48-hour chart is available in every row; the outlook list is as long as the provider's horizon. In Switzerland the outlook is MeteoSwiss's 9-day daily forecast while the hourly chart comes from Open-Meteo's MeteoSwiss ICON-CH1 model (credited in the sources footer). In Poland the whole forecast comes from Open-Meteo. Where the national horizon is short (Austria, Denmark, Greenland) days 4–10 are filled from Open-Meteo/ECMWF by default (switchable in Settings → Outlook); the extended rows are labelled and the sources footer credits Open-Meteo. ² Current conditions measured at the nearest station (named in the Now card where the provider reports one); otherwise the current values come straight from the forecast model. ³ The map section appears where the provider supplies radar, warning polygons or lightning. Cadence and forecast range are properties of each service: DWD animates 5-minute steps two hours back and ahead, ECCC adds extrapolated frames up to one hour ahead, NWS and SMHI are past-only (SMHI always shows its national composite). The configurable radar area (100–500 km) applies to DWD, NWS and ECCC. Germany additionally offers the DWD satellite composite as a map layer (WMS, EPSG:4326). ⁴ The “rain within the next two hours” line in the Now card (and its background notification), derived separately from the radar animation. In Canada the line uses the radar's extrapolated frames and covers one hour. ⁵ Official warnings listed below the Now card. Warning polygons are drawn on the map wherever the provider publishes them: Germany, Sweden, the USA/Puerto Rico, Canada, Norway, Finland, Austria, Switzerland and Ireland (county polygons). Denmark and the European fallback rows use MeteoAlarm feeds (CC BY 4.0); polygons are drawn where the member publishes them, otherwise the warnings stay list-only. Poland's IMGW warnings are matched to the voivodeship and shown list-only. ⁶ Lightning/storm data: Germany draws thunderstorm cells and lightning forecast areas on the map; Denmark/Greenland and Finland draw their recent lightning strikes on the map and also use the data for the storm-nowcast line and notifications. ⁷ Pollen index and bioweather are DWD (Germany) only; in Switzerland the pollen tile shows measured MeteoSwiss concentrations mapped to load classes. Forest fire danger exists in Germany (DWD WBI) and Sweden (SMHI FWIF). The official UV index is published for Germany and Canada only — everywhere else the UV tile shows the Open-Meteo/CAMS hourly curve. Air quality (European AQI), the regional pressure analysis and sun/moon times are available in all rows, including the fallback.

Country-specific limitations:

- **Germany (DWD):** the reference provider — every feature in the table is available, including radar forecast frames, NINA civil-protection alerts, pollen, bioweather and fire danger.
- **Austria (GeoSphere):** short ~3-day AROME horizon and no radar; national warning polygons are drawn on the map, and the INCA nowcast still provides the two-hour rain line. Past weather comes from the SPARTACUS gridded analysis (a synthesised day), not from a single station.
- **Sweden (SMHI):** radar is the past-only national composite at ~2 km pixels — no +2 h forecast frames — with SMHI's colours mapped onto Regenschirm's shared mm/h palette. No past-weather look-back (the corrected archive we found is a whole-series download, too heavy to fetch per day), and VMA civil alerts are matched by county name rather than polygons. Forest fire danger (FWIF) is included.
- **Norway incl. Svalbard (MET Norway):** model-only current conditions (no station observations) and no radar — MET Norway's Radar 2.0 image parameters are not published, so overlays could not be georeferenced reliably; MetAlerts warning polygons are drawn on the map, and the Nowcast API covers the rain-nowcast line instead. No past-weather look-back.
- **Denmark & Greenland (DMI):** warnings come from MeteoAlarm for Denmark (Greenland has no MeteoAlarm feed), and radar is not served (HDF5 only). The HARMONIE horizon is ~3 days (Greenland uses a different model collection). Lightning strikes from MetObs are drawn on the map and feed the storm-nowcast line.
- **Finland (FMI):** no radar — FMI's WMS is evaluation-only in its terms of service, so it is not used. CAP warning polygons and recent lightning strikes are drawn on the map; station observations and archive history are available.
- **USA & Puerto Rico (NWS):** radar is past-only (10-minute RIDGE2 frames, ~2 hours back) and there is no Now-card rain-nowcast line. Past weather is served from the Open-Meteo ERA5 archive rather than NWS station records. Civil alerts are the civil/safety categories of the same CAP feed (e.g. Civil Emergency Message, evacuation, shelter-in-place, AMBER).
- **Canada (ECCC):** the 7-day forecast is built from Citypage half-day periods; the radar's extrapolated frames drive the rain-nowcast line one hour ahead. Canada additionally gets the official UV index.
- **Switzerland (MeteoSwiss):** the outlook comes from MeteoSwiss's localised 9-day point forecast, including its native 10 %/90 % daily precipitation quantiles. The 48-hour chart uses Open-Meteo's MeteoSwiss ICON-CH1 model (credited separately) because MeteoSwiss's hourly CSV files are ~33 MB per parameter. Current conditions and past weather come from the SwissMetNet stations (10-minute values; history from the daily station files). Pollen comes from the MeteoSwiss pollen stations: measured daily concentrations for seven species (alder, birch, hazel, beech, ash, oak, grasses), mapped to the existing load classes with fixed orientation thresholds — the stations do not publish a forecast, so only today's measurement is shown. Warnings and polygons come from MeteoAlarm Switzerland. No radar and no rain-nowcast line.
- **Ireland (Met Éireann):** the 10-day forecast comes from the Met Éireann HARMONIE + ECMWF point forecast (hourly for about 50 hours, then 3-hourly and 6-hourly to day 10), current conditions from the 25 `obs_present.xml` stations, the national text forecast from `National.json`, and county warnings from `warning_IRELAND.json` — warning areas are drawn as county polygons. No radar (the Met Éireann open data portal requires a login for radar products) and no past-weather look-back.
- **Poland (IMGW-PIB):** forecast and hourly chart come from Open-Meteo and are credited separately in the footer; current conditions come from the IMGW Synop stations, warnings from `warningsmeteo` (matched to your voivodeship, list-only — IMGW publishes county TERYT lists, not polygons, and only in Polish), and the river-level tile from IMGW hydrological gauges appears only when the nearest gauge reaches its official warning threshold. No radar, no text report and no past-weather look-back.
- **Everywhere else (Open-Meteo fallback):** forecast, past weather and the universal tiles (air quality, pressure analysis, sun/moon, UV curve) only — no radar, civil alerts, station line or country extras. Official warnings come from MeteoAlarm in most European countries (list-only where the member publishes no polygons); outside Europe no warnings are shown. Places just offshore or on a border can briefly resolve to the fallback if they fall outside the tolerance of the country polygons. Open-Meteo also fills in current weather and the forecast when a national provider is temporarily unreachable, and the sources footer credits it while that fallback is active.

## Features

- **Current weather, 48-hour chart & outlook** from the active national provider (see the table above): precipitation types (rain, sleet, snow, hail) where reported, feels-like temperature, the nearest observation station where the provider has stations, and global solar irradiance where reported. The 48-hour chart switches between **Weather** (temperature and precipitation) and **Wind** (hourly wind arrows, average wind and gusts) with interactive hour details; the outlook rows (length by provider) expand into morning, afternoon and evening periods plus wind. Austria, Denmark and Greenland extend their ~3-day horizon to 10 days from Open-Meteo/ECMWF by default (Settings → Outlook switches it off; the extended tail is labelled and credited separately).
- **Interactive weather map: rain radar, thunderstorms, lightning & warnings** on OpenFreeMap vector maps (light and dark styles, no API key), shown wherever the provider supplies radar, warning polygons or lightning: 5-minute DWD frames two hours back and two hours ahead, past-only animations for SMHI/NWS, extrapolated frames for ECCC, warning polygons in Germany, Sweden, the USA/Puerto Rico, Canada, Norway, Finland, Austria, Switzerland and Ireland, and lightning strikes in Denmark/Greenland and Finland. Toggleable layers depend on the provider — rain wherever radar exists, thunderstorm cells and lightning forecast areas in Germany, recent lightning strikes in Denmark/Greenland and Finland, and a DWD GeoServer satellite composite (Meteosat RGB, day HRV / night IR) in Germany. A playbar, time slider, autoplay and intensity legend appear with radar, including the configurable radar area (100 km, 150 km, 200 km or 500 km around the location; Sweden always shows the national composite). Rain/thunderstorm nowcasts in the Now card jump straight to the map where one exists.
- **Official warnings, civil-protection alerts & text reports:** each provider's own warning feed — DWD warnings plus BBK/NINA civil-protection alerts (MoWaS/NINA, KATWARN, BIWAPP, LHP, police) in Germany, SMHI impact-based warnings plus Swedish VMA (Sveriges Radio/Krisinformation) in Sweden, NOAA/NWS CAP alerts including civil categories in the USA/Puerto Rico, ECCC alerts in Canada, GeoSphere ZAMG warnings in Austria, MET Norway MetAlerts and FMI CAP warnings in Finland/Norway, and MeteoAlarm warnings in Denmark and the European fallback — with source badge, affected area, validity, instructions, sender and all-clear detection. Active warnings sit directly below the Now card, highlighted with a red alert tint or a high-contrast banner. Where the provider publishes one, a briefing row opens its text report: the regional DWD report (`VHDL01`) in Germany, the NWS Area Forecast Discussion in the USA/Puerto Rico, the ECCC Citypage forecast texts in Canada and Met Éireann's national text forecast in Ireland.
- **16 configurable metric tiles with gauges and details:**
  - *Weather:* wind with compass and gusts, humidity with dew point and comfort range, pressure with a 3-hour trend and regional high/low classification, visibility, cloud cover, precipitation (1 h) and sunshine (1 h).
  - *Sun and moon:* sun times with a live horizon arc, day length, sunrise and sunset; moon phase and illumination.
  - *Air quality:* European AQI with a five-band scale and individual pollutants (Open-Meteo / CAMS), and the UV index — official for Germany (DWD) and Canada (ECCC), otherwise the Open-Meteo/CAMS hourly curve — with daily peak time.
  - *Health and hazards:* the DWD pollen index for eight pollen types with a personal allergy filter and three-day detail (Germany only; in Switzerland measured MeteoSwiss pollen concentrations for seven species with the same filter), contextual DWD bioweather (Germany only), the forest fire danger index — DWD WBI in Germany, SMHI FWIF in Sweden (shown from level 3) — the river level: the nearest PEGELONLINE gauge in Germany (shown only while it reports water above the mean high-water mark) or the nearest IMGW hydrological gauge in Poland (shown only from its official warning threshold) — and the contextual **aurora** tile (NOAA SWPC OVATION probability / Kp × darkness × cloud cover; appears only when the combined score is at least 10 %, and is not fetched equatorward of 40° latitude, where aurora displays are practically impossible even during severe storms). Where a provider reports no cloud cover (Met Éireann, IMGW-PIB), the score assumes a clear sky and the detail view shows cloud cover as a dash. Tiles a provider does not supply are hidden, not shown empty.
  - Every tile opens a detail view with explanations, scale bands and sources. Tiles can be hidden, and up to four favourites can be pinned to the Now card.
- **Forecast confidence & climate context:** an opt-in **confidence band** shows the 10–90 % ensemble temperature range of the next three days (40 members from the Open-Meteo Ensemble API) as a shaded band behind the 48-hour temperature curve on Linux and Android; the switch lives under Settings → Forecast (Linux) or the General tab (Android). In Switzerland, MeteoSwiss's native 10 %/90 % daily precipitation quantiles appear as a precipitation range in the expandable day details without any extra request. The hero shows today's forecast mean compared with the **1991–2020 climate normal** for that calendar day (Open-Meteo archive); the 365-day table is fetched lazily once per place on a 0.1° grid and cached immutably.
- **Past weather look-back** where the provider serves history (the button is disabled in Sweden and Norway): in Germany, DWD station observations for any calendar day over the last five years or a single year since 2010, with expandable daily details; elsewhere the provider's own archive — SPARTACUS grids in Austria, climate-daily records in Canada, ClimateData in Denmark/Greenland, station archives in Finland, and the ERA5 archive for the USA/Puerto Rico and the fallback.
- **Saved places and offline cache:** automatic location (XDG Location Portal on Linux, Android `LocationManager` on Android and Wear OS, with an IP fallback) or OpenStreetMap Nominatim city search with an optional federal-state suffix in Germany (*Show state*). Up to ten saved places with live weather previews and a local JSON cache for offline starts. **Compare places** (Linux location popover, Android location sheet) shows the saved places side by side with current conditions and a five-day outlook (Wear OS is left out).
- **Background notifications**, each only where the provider supplies the data: weather warnings (with a minimum severity level), civil-protection alerts (Germany, Sweden, USA/Puerto Rico), rain in the next hour (Germany, Austria, Norway, Canada), nearby thunderstorms (Germany, Denmark/Greenland, Finland), personal pollen load (Germany) and aurora when the combined night-sky score reaches 40 % (throttled to one notification every 12 hours). Linux uses the XDG Background Portal; Android and Wear OS use `WorkManager`.
- **Design, languages and units:** a flat, weather-aware design with an optional window tint that follows the current weather, custom flat weather icons, light/dark/system themes and high-contrast support. The UI is available in **9 languages** — Deutsch, English, Español, Français, Svenska, Norsk (Bokmål), Dansk, Suomi, Polski — with embedded translations. Provider-published texts follow the UI where the service offers a choice: ECCC Citypage texts and alerts switch between English and French (French UI), FMI warnings use the Finnish CAP feed (Finnish UI, English otherwise), GeoSphere warnings are German for the German UI and English otherwise, IMGW warnings are Polish and Met Éireann texts English; MeteoSwiss's numerical products carry no text and its MeteoAlarm warnings are English. Units are configurable (`°C/°F/K`, `km/h–m/s–mph–kn–Bft`, `hPa/mmHg/inHg`, `mm/in`, `m/km`) and the 12/24-hour clock follows the system.

## Platforms

### Linux (GNOME / GTK4 & libadwaita)

The desktop app is written in Rust with GTK4, libadwaita and libshumate. It uses an adaptive two-column layout on wide screens, OpenFreeMap vector tiles in the radar map, a configurable weather background and keyboard shortcuts: `Ctrl+L` chooses a location, `Ctrl+,` opens Settings, `Ctrl+R` or `F5` refreshes, and `Space` starts or pauses the radar loop.

#### GNOME Shell search provider

Regenschirm registers a GNOME Shell search provider (`io.github.bartkrauler.Regenschirm.SearchProvider`). Searching for a saved place or the current location — or for “weather”/“Wetter” — returns up to three results with temperature, condition and rain nowcast (where the active provider supplies one); selecting a result opens the app. Flatpak marks exported search providers disabled by default: enable Regenschirm under **Settings → Search**. The provider runs as an on-demand D-Bus service and does not open a window while searching.

#### GNOME Notification Center widget

An optional GNOME Shell extension replaces the built-in GNOME Weather widget in the notification center (GNOME 48–51). It shows current weather, 24-hour range, wind and gusts, warnings and civil-protection alerts where the provider supplies them, rain and thunderstorm nowcasts where available, a 5-hour forecast, sun times and UV / personal pollen / AQI badges where available. It matches the app's flat cards and weather tint, runs independently even when Regenschirm is closed, and is enabled under **Settings → Notifications → Replace GNOME Weather widget**. On Wayland, log out and back in once after the first installation or an update.

<p align="center">
  <img src="screenshots/gnome-weather-widget.png" width="320" alt="Regenschirm GNOME Notification Center widget showing current conditions, a two-hour dry nowcast, a five-hour forecast and sunset time">
</p>

### Android

A native Material 3 app (`android/app`) built with Jetpack Compose. It shares the same Rust core through `crates/regenschirm-ffi`, uses MapLibre with OpenFreeMap vector tiles, supports an adaptive two-column layout on tablets and foldables, and runs background checks with `WorkManager` — without Google Play Services, Firebase or Google Maps. The radar section, warnings and country-specific tiles follow the same provider availability as on Linux.

Download `Regenschirm-v<version>-android.apk` from the [Releases](https://github.com/bartkrauler/Regenschirm/releases) page and open it on the device (allow installing unknown apps for your browser or file manager). It is distributed on GitHub, not through Google Play.

The app ships **six Jetpack Glance homescreen widgets**, refreshed in the background every 30 minutes:

1. **Weather now** — current weather with an umbrella-shaped 2×2 layout and compact/wide variants.
2. **Weather 24 h** — the next 24 hours as a strip or list.
3. **Weather week** — five days in columns or six rows.
4. **Full forecast** — current weather, next 24 hours and the week in one card.
5. **Air quality** — AQI pill or a 2×2 card with the five-band scale.
6. **Rain radar** — a round radar scope with up to six animated rain frames and the rain nowcast.

<p align="center">
  <img src="screenshots/android-nina-warning.png" width="280" alt="Regenschirm on Android showing an active NINA civil-protection warning with red alert tint, banner and full official instructions">
  &nbsp;&nbsp;
  <img src="screenshots/android-widgets.png" width="280" alt="Regenschirm Android homescreen widgets: weather now umbrella widget, circular rain radar widget, air quality widget and full forecast widget">
</p>

### Wear OS

A standalone Wear OS app (`android/wear`) built with Wear Compose Material 3 and rotary-crown support, again without Google Play Services. Swipeable pages cover the current weather, warnings and text reports where the provider supplies them, hourly and multi-day forecasts, the available measurements with detail views, a compact 100 km rain radar on OpenFreeMap dark tiles where the provider supplies radar, past weather where available and settings — including voice search for cities. A Wear OS tile shows current weather, a 4-hour preview, the rain nowcast and a warning badge; three watchface complications cover temperature, rain nowcast and UV/AQI/pollen.

Download `Regenschirm-v<version>-wear.apk` from the [Releases](https://github.com/bartkrauler/Regenschirm/releases) page and install it on the watch, for example with `adb install -r Regenschirm-v<version>-wear.apk`.

## Installation & building

### Linux — GitHub Flatpak repository (with automatic updates)

The repository is hosted on [GitHub Pages](https://bartkrauler.github.io/Regenschirm/). It uses the GNOME 51 runtime from Flathub, so add that runtime repository if you have not already:

```sh
flatpak remote-add --user --if-not-exists flathub https://flathub.org/repo/flathub.flatpakrepo
flatpak remote-add --user --if-not-exists --no-gpg-verify regenschirm https://bartkrauler.github.io/Regenschirm/repo/
flatpak install --user regenschirm io.github.bartkrauler.Regenschirm
```

Afterwards, `flatpak update` or GNOME Software installs new releases automatically.

### Linux — GitHub Release (Flatpak bundle)

Download the latest `Regenschirm-v<version>-x86_64.flatpak` file from the [Releases](https://github.com/bartkrauler/Regenschirm/releases) page and install it:

```sh
flatpak install --user Regenschirm-v<version>-x86_64.flatpak
```

### Linux — build from source (Flatpak)

Requires `flatpak-builder`, `org.gnome.Sdk//51` and `org.freedesktop.Sdk.Extension.rust-stable//26.08`:

```sh
flatpak-builder --user --install --force-clean build-dir io.github.bartkrauler.Regenschirm.json
```

### Android & Wear OS — build from source

Requires JDK 21, the Android SDK with NDK and `cargo-ndk`. The native Rust libraries are built automatically by Gradle:

```sh
cd android
./gradlew :app:assembleDebug
./gradlew :wear:assembleDebug
```

Release builds are R8-minified. CI builds and tests both apps (`.github/workflows/ci.yml`). The release workflow signs the APK with the key from the `ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS` and `ANDROID_KEY_PASSWORD` repository secrets when they are set; otherwise it falls back to a debug key, which is installable but requires uninstalling an existing app before updating.

## Usage notes

- **Availability follows the place:** radar, warnings, history and the country-specific tiles appear only where the active provider supplies them (see the table at the top). Unsupported sections are hidden automatically rather than shown empty.
- **Settings** are grouped into **General**, **Tiles** and **Notifications**. Under **Tiles**, each dashboard card can be shown or hidden and pinned to the Now card; up to four pinned cards fit, and a fifth replaces the oldest. The opt-in **Confidence band** switch is in **General → Forecast** (Android: General tab); the aurora notification switch sits with the other notification switches.
- **Weather background** can be disabled under **Settings → General → Appearance** if you prefer a neutral window.
- **Weather map:** toggle the layers the provider supplies (rain, thunderstorms/lightning and warning polygons where available) directly on the map. The playbar steps through the radar frames and appears only where radar exists; dragging the slider pauses playback.
- **Keyboard (Linux):** `Ctrl+L` chooses a location, `Ctrl+,` opens Settings, `Ctrl+R` or `F5` refreshes, and `Space` starts or pauses the radar loop.

## Data Sources

No API keys are required. Each place is served by its national service; the in-app source list names only the sources actually used for the place on screen.

- **Germany:** [Deutscher Wetterdienst (DWD)](https://www.dwd.de) — weather, warnings, radar, lightning, pollen, bioweather, UV index, forest fire danger and text reports via [Bright Sky](https://brightsky.dev), [DWD Open Data](https://opendata.dwd.de) & [DWD GeoServer](https://maps.dwd.de) (satellite layer); river levels from [PEGELONLINE](https://www.pegelonline.wsv.de) (WSV, DL-DE-Zero-2.0); civil-protection alerts from [BBK / warnung.bund.de](https://warnung.bund.de) (MoWaS/NINA, KATWARN, BIWAPP, LHP, police)
- **Austria:** [GeoSphere Austria](https://data.hub.geosphere.at) (CC BY 4.0) — TAWES stations, AROME forecasts, INCA nowcast, ZAMG warnings, SPARTACUS history
- **Sweden:** [SMHI](https://opendata.smhi.se) (CC BY 4.0) — SNOW1g forecasts, METOBS stations, IBWW warnings, national radar composite, FWIF fire danger; Swedish VMA civil alerts via [Sveriges Radio](https://vmaapi.sr.se) / Krisinformation.se
- **Norway (incl. Svalbard):** [MET Norway](https://api.met.no) (CC BY 4.0) — Locationforecast, Nowcast API, MetAlerts
- **Denmark & Greenland:** [DMI](https://opendataapi.dmi.dk) (CC BY 4.0) — HARMONIE forecasts, MetObs stations and lightning, ClimateData history; Denmark warnings via [MeteoAlarm](https://meteoalarm.org) (CC BY 4.0)
- **Finland:** [FMI](https://opendata.fmi.fi) (CC BY 4.0) — HARMONIE/ECMWF forecasts, WFS station observations and lightning, CAP warnings
- **Ireland:** [Met Éireann](https://www.met.ie) Open Data (custom open licence, attribution required) — HARMONIE/ECMWF point forecast, present weather observations, county warnings and national text forecast; county polygons from [geoBoundaries](https://www.geoboundaries.org) (Ordnance Survey Ireland, CC BY 4.0)
- **Poland:** [IMGW-PIB](https://danepubliczne.imgw.pl) open data (public sector information, attribution required) — Synop station observations, meteorological warnings and hydrological gauges; forecast from [Open-Meteo](https://open-meteo.com) (CC BY 4.0); voivodeship polygons from geoBoundaries (OpenStreetMap, ODbL)
- **USA & Puerto Rico:** [NOAA / National Weather Service](https://api.weather.gov) — point/grid forecasts, station observations, CAP alerts (incl. civil categories), Area Forecast Discussions, RIDGE2 radar; past weather via the [Open-Meteo](https://open-meteo.com) ERA5 archive
- **Canada:** [Environment and Climate Change Canada](https://api.weather.gc.ca) — Citypage weather (current, hourly, 7-day periods, forecast texts, official UV index), weather alerts with polygons, climate-daily history, GeoMet radar
- **Switzerland:** [MeteoSwiss Open Data](https://www.meteoswiss.admin.ch) (Open Data, source must be cited) — localised 9-day point forecast with native precipitation quantiles, SwissMetNet 10-minute stations and daily history, pollen station measurements; warnings via [MeteoAlarm](https://meteoalarm.org) (CC BY 4.0); hourly forecast from [Open-Meteo](https://open-meteo.com) (CC BY 4.0, MeteoSwiss ICON-CH1 model)
- **Everywhere else:** [Open-Meteo](https://open-meteo.com) (CC BY 4.0) forecasts and ERA5 past weather; European warnings via [MeteoAlarm](https://meteoalarm.org) (CC BY 4.0, EUMETNET members). Open-Meteo also fills days 4–10 where the national horizon is short (Austria, Denmark, Greenland; on by default, switchable in Settings)
- Air quality & regional pressure analysis: [Open-Meteo](https://open-meteo.com) (CAMS & DWD ICON, CC BY 4.0); **forecast confidence band** from the Open-Meteo [Ensemble API](https://ensemble-api.open-meteo.com) (ICON seamless, 40 members, 10–90 % percentiles computed locally) and **1991–2020 climate normals** from the Open-Meteo [Archive API](https://archive-api.open-meteo.com) (daily mean temperature, 1991–2020); sun & moon times: [sunrise-sunset.org](https://sunrise-sunset.org)
- **Aurora:** [NOAA Space Weather Prediction Center](https://www.swpc.noaa.gov) (public domain) — OVATION aurora probability grid and 3-day planetary Kp forecast
- Vector map tiles (radar regions): [OpenFreeMap](https://openfreemap.org), [OpenMapTiles](https://openmaptiles.org) & [OpenStreetMap](https://www.openstreetmap.org/copyright); city search: [Nominatim](https://nominatim.org); country borders for provider resolution: [Natural Earth](https://www.naturalearthdata.com) (public domain), with Switzerland from [swisstopo](https://www.swisstopo.admin.ch) and Ireland/Poland from geoBoundaries (Ordnance Survey Ireland CC BY 4.0 / OpenStreetMap ODbL); station coordinates in Ireland and Poland from OpenStreetMap (ODbL)
- IP location fallback: [ipwho.is](https://ipwho.is)

## License

Licensed under the [GNU General Public License v3.0 or later](LICENSE).
