/* Regenschirm GNOME Shell Extension
 *
 * Replaces GNOME Shell's built-in WeatherSection in the notification center
 * with an independent Regenschirm widget backed by the Rust core over D-Bus
 * (`WidgetData.GetSnapshot`).
 *
 * Architecture:
 * - `src/widget.rs` installs and enables this extension and mirrors app
 *   settings into `widget-config.json`; `readLatestConfig()` watches both the
 *   native and Flatpak cache paths and picks the newest mtime.
 * - Snapshot RPCs go to the app's on-demand D-Bus service (`src/search_provider.rs`,
 *   bus `io.github.bartkrauler.Regenschirm.SearchProvider`, interface
 *   `...WidgetData`): `GetSnapshot(lat, lon, place)` returns WidgetSnapshot JSON,
 *   `GetIpLocation()` returns `{lat, lon, place}` JSON.
 * - Location comes from city config, GeoClue (when enabled) or the IP fallback.
 *   Snapshots are cached for 10 min (1 min retry on failure) and re-checked
 *   every 60 s while the calendar is mapped. Timer, monitor, GeoClue client and
 *   D-Bus cancellable lifecycles are owned by RegenschirmSection and torn down
 *   in destroy().
 * - All formatting/language/unit logic lives in `weatherLogic.js` so it can be
 *   unit-tested with `gjs -m tests/weather_logic_test.js` without Shell imports.
 */

import Clutter from 'gi://Clutter';
import Geoclue from 'gi://Geoclue';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import GObject from 'gi://GObject';
import Pango from 'gi://Pango';
import Shell from 'gi://Shell';
import St from 'gi://St';

import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

import * as Logic from './weatherLogic.js';

try {
    Gio._promisify(Geoclue.Simple, 'new');
} catch {
    // Already promisified by GNOME Shell.
}

const APP_DESKTOP_ID = 'io.github.bartkrauler.Regenschirm.desktop';
const SEARCH_BUS_NAME = 'io.github.bartkrauler.Regenschirm.SearchProvider';
const SEARCH_OBJECT_PATH = '/io/github/bartkrauler/Regenschirm/SearchProvider';
const WIDGET_INTERFACE = 'io.github.bartkrauler.Regenschirm.WidgetData';
const SNAPSHOT_TTL_MS = 10 * 60 * 1000;
const SNAPSHOT_RETRY_MS = 60 * 1000;
const NOWCAST_MAX_AGE_MS = 30 * 60 * 1000;
const D_BUS_TIMEOUT_MS = 20000;

/**
 * Cache locations of `widget-config.json` written atomically by the app
 * (`src/widget.rs`). Inside Flatpak XDG_CACHE_HOME points into the sandbox, so
 * the native path is checked alongside ~/.var/app.
 */
function configCandidates() {
    const home = GLib.get_home_dir();
    const flatpak = GLib.build_filenamev([
        home, '.var', 'app', 'io.github.bartkrauler.Regenschirm',
        'cache', 'regenschirm', 'widget-config.json',
    ]);
    const native = GLib.build_filenamev([
        GLib.get_user_cache_dir(), 'regenschirm', 'widget-config.json',
    ]);
    return flatpak === native ? [flatpak] : [flatpak, native];
}

/**
 * Reads the newest valid config candidate by mtime (seconds + microseconds),
 * bridging the native/Flatpak cache split without ever using a stale copy.
 */
function readLatestConfig() {
    let best = null;
    let bestMtime = -1;
    let bestUsec = -1;

    for (const path of configCandidates()) {
        const file = Gio.File.new_for_path(path);
        try {
            const info = file.query_info(
                `${Gio.FILE_ATTRIBUTE_TIME_MODIFIED},${Gio.FILE_ATTRIBUTE_TIME_MODIFIED_USEC}`,
                Gio.FileQueryInfoFlags.NONE,
                null
            );
            const mtime = info.get_attribute_uint64(Gio.FILE_ATTRIBUTE_TIME_MODIFIED);
            const usec = info.get_attribute_uint32(Gio.FILE_ATTRIBUTE_TIME_MODIFIED_USEC);
            if (mtime < bestMtime || (mtime === bestMtime && usec <= bestUsec))
                continue;
            const [ok, bytes] = file.load_contents(null);
            if (!ok)
                continue;
            const text = new TextDecoder().decode(bytes);
            const parsed = JSON.parse(text);
            if (parsed && typeof parsed === 'object') {
                best = parsed;
                bestMtime = mtime;
                bestUsec = usec;
            }
        } catch {
            // File does not exist yet or is being updated.
        }
    }
    return best;
}

/** Finite in-range coordinates; 0,0 means "unset" unless allowOrigin (explicit city) is set. */
function validCoords(lat, lon, allowOrigin = false) {
    return typeof lat === 'number' && typeof lon === 'number' &&
        !Number.isNaN(lat) && !Number.isNaN(lon) &&
        lat >= -90 && lat <= 90 && lon >= -180 && lon <= 180 &&
        (allowOrigin || lat !== 0 || lon !== 0);
}

/**
 * Promise wrapper around a session D-Bus call to the app's WidgetData service.
 * `parameters` must match the signatures in `src/search_provider.rs`; the JSON
 * payload is returned as the first element of the reply tuple.
 */
function callWidgetData(method, parameters, cancellable, timeoutMs = D_BUS_TIMEOUT_MS) {
    return new Promise((resolve, reject) => {
        Gio.DBus.session.call(
            SEARCH_BUS_NAME,
            SEARCH_OBJECT_PATH,
            WIDGET_INTERFACE,
            method,
            parameters,
            null,
            Gio.DBusCallFlags.NONE,
            timeoutMs,
            cancellable,
            (connection, result) => {
                try {
                    resolve(connection.call_finish(result));
                } catch (error) {
                    reject(error);
                }
            }
        );
    });
}

/**
 * Notification-center widget actor. Owns the UI tree, config/location state,
 * snapshot cache, GeoClue lifecycle and timers. `_fetchGen` drops async
 * replies for a superseded location or after destroy(); `_render()` is a pure
 * projection of `_config`, `_location` and `_data` and is safe to call on map,
 * config changes, timer ticks and async completion.
 */
const RegenschirmSection = GObject.registerClass(
class RegenschirmSection extends St.Button {
    _init(extensionPath) {
        super._init({
            style_class: 'weather-button regenschirm-widget',
            can_focus: true,
            x_expand: true,
        });

        this._iconDir = GLib.build_filenamev([extensionPath, 'icons']);
        this._iconCache = new Map();
        this._bgClass = null;
        this._destroyed = false;
        this._fetchGen = 0;
        this._cancellable = new Gio.Cancellable();

        this._config = readLatestConfig() ?? {};
        this._location = null; // {lat, lon, place, source}
        this._gclue = null;
        this._gclueSignalId = 0;
        this._gclueStarting = false;
        this._ipNextTry = 0;
        this._monitors = [];
        this._reloadTimerId = 0;
        this._refreshTimerId = 0;

        this._data = {
            snapshot: null,
            tSnapshot: 0,
            nextRefreshAt: 0,
            loading: false,
            refreshPending: false,
        };

        this._locationSettings = null;
        this._locationSettingsId = 0;
        try {
            this._locationSettings = new Gio.Settings({schema_id: 'org.gnome.system.location'});
            this._locationSettingsId = this._locationSettings.connect(
                'changed::enabled',
                () => this._resolveLocation(true)
            );
        } catch {
            // Optional on minimal setups.
        }

        this._buildUi();
        this._watchConfig();
        this._resolveLocation(false);
        this._render();
    }

    _buildUi() {
        this._box = new St.BoxLayout({
            style_class: 'weather-box regenschirm-box',
            orientation: Clutter.Orientation.VERTICAL,
            x_expand: true,
        });
        this.child = this._box;
        // 1. Header: location + timestamp
        const headerBox = new St.BoxLayout({
            style_class: 'weather-header-box',
            x_expand: true,
        });
        this._placeLabel = new St.Label({
            style_class: 'weather-header',
            x_align: Clutter.ActorAlign.START,
            x_expand: true,
        });
        this._placeLabel.clutter_text.ellipsize = Pango.EllipsizeMode.END;
        this._stampLabel = new St.Label({
            style_class: 'weather-header location regenschirm-stamp',
            x_align: Clutter.ActorAlign.END,
            y_align: Clutter.ActorAlign.CENTER,
        });
        headerBox.add_child(this._placeLabel);
        headerBox.add_child(this._stampLabel);
        this._box.add_child(headerBox);
        this.label_actor = this._placeLabel;

        // Status fallback label (loading / error / no location)
        this._statusLabel = new St.Label({
            style_class: 'regenschirm-status',
            x_align: Clutter.ActorAlign.START,
            visible: false,
        });
        this._box.add_child(this._statusLabel);

        // 2. Hero row: icon + current temp/condition | 24h range + wind
        this._heroBox = new St.BoxLayout({
            style_class: 'regenschirm-hero',
            x_expand: true,
            visible: false,
        });
        this._heroIcon = this._icon('regenschirm-cloudy', 40);
        this._heroIcon.add_style_class_name('regenschirm-hero-icon');
        const heroLeft = new St.BoxLayout({
            orientation: Clutter.Orientation.VERTICAL,
            x_expand: true,
            y_align: Clutter.ActorAlign.CENTER,
        });
        this._heroTemp = new St.Label({
            style_class: 'regenschirm-hero-temp',
            x_align: Clutter.ActorAlign.START,
        });
        this._heroCond = new St.Label({
            style_class: 'regenschirm-dim',
            x_align: Clutter.ActorAlign.START,
        });
        this._heroCond.clutter_text.ellipsize = Pango.EllipsizeMode.END;
        heroLeft.add_child(this._heroTemp);
        heroLeft.add_child(this._heroCond);

        const heroRight = new St.BoxLayout({
            orientation: Clutter.Orientation.VERTICAL,
            x_align: Clutter.ActorAlign.END,
            y_align: Clutter.ActorAlign.CENTER,
        });
        this._rangeLabel = new St.Label({
            style_class: 'regenschirm-range',
            x_align: Clutter.ActorAlign.END,
        });
        this._windBox = new St.BoxLayout({
            style_class: 'regenschirm-wind-box',
            x_align: Clutter.ActorAlign.END,
            y_align: Clutter.ActorAlign.CENTER,
        });
        this._windIcon = this._themeIcon('weather-windy-symbolic', 14);
        this._windLabel = new St.Label({
            style_class: 'regenschirm-dim',
            x_align: Clutter.ActorAlign.END,
            y_align: Clutter.ActorAlign.CENTER,
        });
        this._windBox.add_child(this._windIcon);
        this._windBox.add_child(this._windLabel);
        heroRight.add_child(this._rangeLabel);
        heroRight.add_child(this._windBox);

        this._heroBox.add_child(this._heroIcon);
        this._heroBox.add_child(heroLeft);
        this._heroBox.add_child(heroRight);
        this._box.add_child(this._heroBox);

        // 3. Active warning pill (hidden when no active alerts)
        this._alertBox = new St.BoxLayout({
            style_class: 'regenschirm-alert',
            x_expand: true,
            visible: false,
        });
        this._alertIcon = this._themeIcon('dialog-warning-symbolic', 14);
        this._alertIcon.add_style_class_name('regenschirm-alert-icon');
        this._alertLabel = new St.Label({
            style_class: 'regenschirm-alert-text',
            x_expand: true,
            x_align: Clutter.ActorAlign.START,
            y_align: Clutter.ActorAlign.CENTER,
        });
        this._alertLabel.clutter_text.ellipsize = Pango.EllipsizeMode.END;
        this._alertExtra = new St.Label({
            style_class: 'regenschirm-alert-extra',
            x_align: Clutter.ActorAlign.END,
            y_align: Clutter.ActorAlign.CENTER,
            visible: false,
        });
        this._alertBox.add_child(this._alertIcon);
        this._alertBox.add_child(this._alertLabel);
        this._alertBox.add_child(this._alertExtra);
        this._box.add_child(this._alertBox);

        // 3b. Thunderstorm / lightning nowcast pill (hidden unless active/approaching)
        this._stormBox = new St.BoxLayout({
            style_class: 'regenschirm-storm',
            x_expand: true,
            visible: false,
        });
        this._stormIcon = this._themeIcon('weather-storm-symbolic', 14);
        this._stormLabel = new St.Label({
            x_expand: true,
            x_align: Clutter.ActorAlign.START,
            y_align: Clutter.ActorAlign.CENTER,
        });
        this._stormLabel.clutter_text.ellipsize = Pango.EllipsizeMode.END;
        this._stormBox.add_child(this._stormIcon);
        this._stormBox.add_child(this._stormLabel);
        this._box.add_child(this._stormBox);

        // 4. Rain nowcast line
        this._nowcastBox = new St.BoxLayout({
            style_class: 'regenschirm-nowcast',
            x_expand: true,
            visible: false,
        });
        this._nowcastIcon = this._themeIcon('weather-showers-symbolic', 14);
        this._nowcastIcon.add_style_class_name('regenschirm-nowcast-icon');
        this._nowcastLabel = new St.Label({
            style_class: 'regenschirm-nowcast-text',
            x_expand: true,
            x_align: Clutter.ActorAlign.START,
            y_align: Clutter.ActorAlign.CENTER,
        });
        this._nowcastLabel.clutter_text.ellipsize = Pango.EllipsizeMode.END;
        this._nowcastBox.add_child(this._nowcastIcon);
        this._nowcastBox.add_child(this._nowcastLabel);
        this._box.add_child(this._nowcastBox);

        // 5. 5-hour forecast grid (time, icon, temp, precip probability)
        const layout = new Clutter.GridLayout({
            orientation: Clutter.Orientation.VERTICAL,
            column_homogeneous: true,
        });
        this._forecastGrid = new St.Widget({
            style_class: 'weather-grid regenschirm-grid',
            layout_manager: layout,
            x_expand: true,
            visible: false,
        });
        layout.hookup_style(this._forecastGrid);
        this._box.add_child(this._forecastGrid);

        // 6. Contextual footer: next sunrise/sunset + UV (if >= 3) / AQI (if > 40)
        this._metaBox = new St.BoxLayout({
            style_class: 'regenschirm-meta',
            x_expand: true,
            visible: false,
        });
        this._sunBox = new St.BoxLayout({
            style_class: 'regenschirm-sun-box',
            x_expand: true,
            x_align: Clutter.ActorAlign.START,
            y_align: Clutter.ActorAlign.CENTER,
        });
        this._sunIcon = this._themeIcon('daytime-sunset-symbolic', 14);
        this._sunLabel = new St.Label({
            style_class: 'regenschirm-dim',
            y_align: Clutter.ActorAlign.CENTER,
        });
        this._sunBox.add_child(this._sunIcon);
        this._sunBox.add_child(this._sunLabel);

        this._badgesBox = new St.BoxLayout({
            style_class: 'regenschirm-badges',
            x_align: Clutter.ActorAlign.END,
            y_align: Clutter.ActorAlign.CENTER,
        });
        this._metaBox.add_child(this._sunBox);
        this._metaBox.add_child(this._badgesBox);
        this._box.add_child(this._metaBox);
    }

    _fileIcon(name) {
        if (!this._iconCache.has(name)) {
            const file = Gio.File.new_for_path(
                GLib.build_filenamev([this._iconDir, `${name}.svg`])
            );
            this._iconCache.set(name, new Gio.FileIcon({file}));
        }
        return this._iconCache.get(name);
    }

    _icon(name, size) {
        return new St.Icon({
            gicon: this._fileIcon(name),
            icon_size: size,
            y_align: Clutter.ActorAlign.CENTER,
        });
    }

    // Theme icons for the monochrome status glyphs: librsvg in libst ignores
    // the stroke-only classes GTK uses in data/icons, so file icons would fill.
    _themeIcon(name, size) {
        return new St.Icon({
            icon_name: name,
            icon_size: size,
            y_align: Clutter.ActorAlign.CENTER,
        });
    }

    _setWeatherBackground(cls) {
        if (this._bgClass === cls)
            return;
        if (this._bgClass)
            this._box.remove_style_class_name(this._bgClass);
        this._bgClass = cls;
        if (cls)
            this._box.add_style_class_name(cls);
    }

    _watchConfig() {
        for (const path of configCandidates()) {
            try {
                const monitor = Gio.File.new_for_path(path).monitor_file(
                    Gio.FileMonitorFlags.NONE, null
                );
                monitor.connect('changed', () => this._scheduleConfigReload());
                this._monitors.push(monitor);
            } catch {
                // Parent directory may not exist yet; vfunc_map still re-reads config.
            }
        }
    }

    _scheduleConfigReload() {
        if (this._destroyed)
            return;
        if (this._reloadTimerId)
            GLib.source_remove(this._reloadTimerId);
        this._reloadTimerId = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 250, () => {
            this._reloadTimerId = 0;
            this._reloadConfig();
            return GLib.SOURCE_REMOVE;
        });
    }

    _reloadConfig() {
        if (this._destroyed)
            return;
        const prev = this._config;
        const next = readLatestConfig() ?? {};
        this._config = next;

        const locChanged = prev.location_mode !== next.location_mode ||
            prev.lat !== next.lat ||
            prev.lon !== next.lon ||
            prev.place !== next.place ||
            prev.show_state !== next.show_state ||
            prev.show_country !== next.show_country;
        const pollenChanged = JSON.stringify(prev.pollen_filter ?? []) !==
            JSON.stringify(next.pollen_filter ?? []);

        if (locChanged) {
            // Force a fresh snapshot even when the coordinates did not move
            // (e.g. show_state or location_mode changed the resolved place).
            this._markSnapshotStale();
            this._resolveLocation(true);
            return;
        }
        if (pollenChanged)
            this._markSnapshotStale();
        this._refreshIfStale();
        this._render();
    }

    _markSnapshotStale() {
        this._data.nextRefreshAt = 0;
        if (this._data.loading)
            this._data.refreshPending = true;
    }

    _startRefreshTimer() {
        if (this._refreshTimerId)
            return;
        // The calendar can stay open for hours; keep warnings, rain times and
        // the clock current without waiting for the next map/unmap cycle.
        this._refreshTimerId = GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, 60, () => {
            if (this._destroyed)
                return GLib.SOURCE_REMOVE;
            this._refreshIfStale();
            this._render();
            return GLib.SOURCE_CONTINUE;
        });
    }

    _stopRefreshTimer() {
        if (this._refreshTimerId) {
            GLib.source_remove(this._refreshTimerId);
            this._refreshTimerId = 0;
        }
    }

    vfunc_map() {
        super.vfunc_map();
        if (this._destroyed)
            return;
        this._reloadConfig();
        this._startRefreshTimer();
    }

    vfunc_unmap() {
        this._stopRefreshTimer();
        super.vfunc_unmap();
    }

    vfunc_clicked() {
        const app = Shell.AppSystem.get_default().lookup_app(APP_DESKTOP_ID);
        if (app)
            app.activate();
        Main.overview.hide();
        Main.panel.closeCalendar();
    }

    _stopClient(client) {
        if (!client)
            return;
        try {
            client.call_stop(null, (source, result) => {
                try {
                    source.call_stop_finish(result);
                } catch {
                    // Client already gone.
                }
            });
        } catch {
            // Client already gone.
        }
    }

    _stopGeoclue() {
        if (this._gclue) {
            if (this._gclueSignalId) {
                this._gclue.disconnect(this._gclueSignalId);
                this._gclueSignalId = 0;
            }
            // Disconnecting the signal is not enough: GeoClue keeps tracking
            // and the shell location indicator stays on until the client stops.
            this._stopClient(this._gclue.get_client());
        }
        this._gclue = null;
    }

    /**
     * Chooses the active location source: manual city config, else GeoClue
     * when system location is enabled, else the throttled IP lookup from the
     * Rust core. Seeds auto mode with the last saved config coordinates so the
     * widget can render immediately while GeoClue resolves.
     */
    _resolveLocation(forceReset) {
        if (this._destroyed)
            return;
        const previousLocation = this._location;
        const mode = this._config.location_mode ?? 'auto';
        const cfgHasCoords = validCoords(this._config.lat, this._config.lon, mode === 'city');

        if (mode === 'city') {
            this._stopGeoclue();
            if (cfgHasCoords) {
                this._setLocation(
                    this._config.lat,
                    this._config.lon,
                    this._config.place || '',
                    'city'
                );
            } else {
                this._clearLocation();
            }
            return;
        }

        // Auto mode: seed immediately with last saved coordinates if available,
        // then refine via Geoclue (or IP fallback when Geoclue is unavailable).
        if (cfgHasCoords && (!this._location || forceReset || this._location.source === 'city')) {
            this._setLocation(
                this._config.lat,
                this._config.lon,
                this._config.place || '',
                'config'
            );
        }

        const geoAllowed = this._locationSettings
            ? this._locationSettings.get_boolean('enabled')
            : true;

        if (geoAllowed) {
            this._startGeoclue();
        } else {
            this._stopGeoclue();
            if (!this._location)
                this._tryIpLocation();
        }

        // The async GeoClue path (or a same-place config change) may not have
        // updated or rendered anything.
        if (this._location === previousLocation) {
            this._refreshIfStale();
            this._render();
        }
    }

    async _startGeoclue() {
        if (this._gclue) {
            if (!this._gclueSignalId) {
                this._gclueSignalId = this._gclue.connect(
                    'notify::location',
                    () => this._onGeoclueLocation()
                );
                this._onGeoclueLocation();
            }
            return;
        }
        if (this._gclueStarting)
            return;
        this._gclueStarting = true;

        try {
            const service = await Geoclue.Simple.new(
                'org.gnome.Shell',
                Geoclue.AccuracyLevel.CITY,
                this._cancellable
            );
            if (this._destroyed || (this._config.location_mode ?? 'auto') !== 'auto') {
                this._stopClient(service.get_client());
                return;
            }
            this._gclue = service;
            this._gclue.get_client().distance_threshold = 5000;
            if ((this._config.location_mode ?? 'auto') === 'auto') {
                this._gclueSignalId = this._gclue.connect(
                    'notify::location',
                    () => this._onGeoclueLocation()
                );
                this._onGeoclueLocation();
            }
        } catch {
            if (!this._destroyed && !this._location)
                this._tryIpLocation();
        } finally {
            this._gclueStarting = false;
        }
    }

    _onGeoclueLocation() {
        const loc = this._gclue?.location;
        if (!loc || !validCoords(loc.latitude, loc.longitude))
            return;
        // A moved fix must not keep the previous city's name; the next snapshot
        // fills the provider's warning-area name.
        this._setLocation(loc.latitude, loc.longitude, '', 'geoclue');
    }

    /** Fallback location from the Rust core's IP endpoint, retried at most every 10 min. */
    async _tryIpLocation() {
        if (this._destroyed || Date.now() < this._ipNextTry ||
            (this._config.location_mode ?? 'auto') !== 'auto')
            return;
        const gen = this._fetchGen;
        // Offline or without a usable answer: try again in 10 minutes, not every minute.
        this._ipNextTry = Date.now() + 10 * 60 * 1000;
        try {
            const reply = await callWidgetData('GetIpLocation', null, this._cancellable, 15000);
            if (this._destroyed || gen !== this._fetchGen ||
                (this._config.location_mode ?? 'auto') !== 'auto')
                return;
            const r = JSON.parse(reply.deepUnpack()[0]);
            if (!validCoords(r?.lat, r?.lon)) {
                this._render();
                return;
            }
            if (!this._location) {
                this._setLocation(r.lat, r.lon, r.place || '', 'ip');
                this._ipNextTry = 0;
            }
        } catch {
            if (!this._destroyed && gen === this._fetchGen)
                this._render();
        }
    }

    _clearLocation() {
        this._fetchGen++;
        this._location = null;
        this._resetData();
        this._render();
    }

    _resetData() {
        this._data = {
            snapshot: null,
            tSnapshot: 0,
            nextRefreshAt: 0,
            loading: false,
            refreshPending: false,
        };
    }

    _setLocation(lat, lon, place, source) {
        const prev = this._location;
        // ~1 km jitter threshold: ignore GPS noise without missing a real move.
        const moved = !prev ||
            Math.abs(prev.lat - lat) > 0.01 ||
            Math.abs(prev.lon - lon) > 0.01;

        // A moved fix drops the old city name instead of mislabelling the new
        // weather; jitter within the threshold keeps the current name.
        this._location = {lat, lon, place: moved ? (place || '') : (place || prev?.place || ''), source};
        if (moved) {
            this._fetchGen++;
            this._resetData();
        } else if (place && place !== prev.place) {
            this._location.place = place;
        }
        this._refreshIfStale();
        this._render();
    }

    _refreshIfStale() {
        if (this._destroyed)
            return;
        if (!this._location) {
            if ((this._config.location_mode ?? 'auto') === 'auto' &&
                !this._gclueStarting && !this._gclue)
                this._tryIpLocation();
            return;
        }
        if (this._data.loading)
            return;
        if (Date.now() < this._data.nextRefreshAt)
            return;
        this._fetchSnapshot();
    }

    /**
     * Requests a fresh WidgetSnapshot over D-Bus. On error the last good
     * snapshot stays visible and retry happens sooner than the full TTL. A
     * config/place change during the request bumps `_fetchGen` (reply dropped)
     * or sets `refreshPending` so the new settings are fetched next.
     */
    async _fetchSnapshot() {
        if (this._destroyed || !this._location)
            return;
        const gen = this._fetchGen;
        const {lat, lon, place} = this._location;
        const hadData = !!this._data.snapshot;
        this._data.loading = true;
        if (!hadData)
            this._render();

        let snapshot = null;
        try {
            const reply = await callWidgetData(
                'GetSnapshot',
                new GLib.Variant('(dds)', [lat, lon, place || '']),
                this._cancellable
            );
            if (this._destroyed || gen !== this._fetchGen)
                return;
            snapshot = JSON.parse(reply.deepUnpack()[0]);
        } catch {
            // Keep the last good snapshot; retry sooner than the full TTL.
        }

        if (this._destroyed || gen !== this._fetchGen)
            return;
        this._data.loading = false;
        const now = Date.now();
        const hasData = snapshot && typeof snapshot === 'object' &&
            (!!snapshot.current || (Array.isArray(snapshot.hourly_5h) && snapshot.hourly_5h.length > 0));
        if (hasData) {
            this._data.snapshot = snapshot;
            this._data.tSnapshot = now;
            this._data.nextRefreshAt = now + SNAPSHOT_TTL_MS;
        } else {
            if (!this._data.snapshot && snapshot && typeof snapshot === 'object')
                this._data.snapshot = snapshot;
            this._data.nextRefreshAt = now + SNAPSHOT_RETRY_MS;
        }
        this._render();
        if (this._data.refreshPending) {
            this._data.refreshPending = false;
            this._data.nextRefreshAt = 0;
            this._refreshIfStale();
        }
    }

    /**
     * Projects the cached snapshot + config + location into the St UI using
     * `weatherLogic.js` for all formatting. Nowcasts are hidden when older
     * than NOWCAST_MAX_AGE_MS so stale rain/storm text is not shown as live.
     */
    _render() {
        if (this._destroyed)
            return;

        const lang = Logic.resolveLanguage(this._config);
        const tempUnit = this._config.unit_temperature ?? 'c';
        const windUnit = this._config.unit_wind ?? 'kmh';
        const nowMs = Date.now();
        const snapshot = this._data.snapshot;

        this._placeLabel.text = this._location?.place || snapshot?.place || Logic.t('myLocation', lang);

        const stampMs = snapshot?.current?.timestamp
            ? Date.parse(snapshot.current.timestamp)
            : NaN;
        this._stampLabel.text = !Number.isNaN(stampMs) ? Logic.formatClock(stampMs) : '';

        if (!this._location) {
            this._showStatus(Logic.t('noLocation', lang));
            return;
        }

        if (!snapshot || (!snapshot.current &&
            !(Array.isArray(snapshot.hourly_5h) && snapshot.hourly_5h.length > 0))) {
            this._showStatus(this._data.loading
                ? Logic.t('loading', lang)
                : Logic.t('unavailable', lang));
            return;
        }

        this._statusLabel.hide();

        const hourly = Logic.buildHourlyView(snapshot.hourly_5h, nowMs);

        // Hero row
        const cur = snapshot.current;
        if (cur) {
            this._heroIcon.gicon = this._fileIcon(Logic.weatherIcon(cur.icon));
            this._heroTemp.text = Logic.formatHeroTemp(cur.temperature, tempUnit, lang);
            this._heroCond.text = Logic.conditionText(cur.condition, lang);
            this._heroCond.visible = this._heroCond.text.length > 0;

            if (typeof snapshot.tmin_24h === 'number' && typeof snapshot.tmax_24h === 'number') {
                this._rangeLabel.text =
                    `↑ ${Logic.formatShortTemp(snapshot.tmax_24h, tempUnit)}  ↓ ${Logic.formatShortTemp(snapshot.tmin_24h, tempUnit)}`;
                this._rangeLabel.show();
            } else {
                this._rangeLabel.hide();
            }

            const wind = Logic.formatWindSummary(
                cur.wind_speed, cur.wind_direction, cur.wind_gust, windUnit, lang
            );
            this._windLabel.text = wind;
            this._windBox.visible = wind.length > 0;
            this._heroBox.show();
        } else {
            this._heroBox.hide();
        }

        const bg = cur && this._config.weather_background !== false
            ? Logic.weatherBgClass(cur.icon)
            : null;
        this._setWeatherBackground(bg);

        // Provider + civil alert pill (only when active)
        const alert = Logic.pickTopAlert(snapshot, nowMs, lang);
        if (alert) {
            if (alert.civil)
                this.add_style_class_name('rs-civil-alert');
            else
                this.remove_style_class_name('rs-civil-alert');
            for (const sev of ['minor', 'moderate', 'severe', 'extreme'])
                this._alertBox.remove_style_class_name(`severity-${sev}`);
            this._alertBox.add_style_class_name(`severity-${alert.severity}`);
            this._alertLabel.text = alert.until
                ? `${alert.title} · ${alert.until}`
                : alert.title;
            if (alert.extraCount > 0) {
                this._alertExtra.text = `+${alert.extraCount}`;
                this._alertExtra.show();
            } else {
                this._alertExtra.hide();
            }
            this._alertBox.show();
        } else {
            this.remove_style_class_name('rs-civil-alert');
            this._alertBox.hide();
        }

        // Thunderstorm / lightning nowcast (hidden when stale or no storm)
        const snapshotFresh = this._data.tSnapshot &&
            nowMs - this._data.tSnapshot < NOWCAST_MAX_AGE_MS;
        const stormText = snapshotFresh && snapshot.storm_nowcast
            ? Logic.formatStormNowcast(
                Logic.ageNowcast(snapshot.storm_nowcast, snapshot.updated_ms, nowMs),
                lang,
                nowMs
            )
            : null;
        if (stormText) {
            this._stormLabel.text = stormText;
            this._stormBox.show();
        } else {
            this._stormBox.hide();
        }

        // Rain nowcast (hidden when stale or outside provider coverage)
        const nowcast = snapshotFresh && snapshot.rain_nowcast
            ? Logic.formatNowcast(
                Logic.ageNowcast(snapshot.rain_nowcast, snapshot.updated_ms, nowMs),
                lang,
                nowMs
            )
            : null;
        if (nowcast) {
            this._nowcastLabel.text = nowcast.text;
            if (nowcast.active) {
                this._nowcastBox.add_style_class_name('regenschirm-nowcast-rain');
                this._nowcastIcon.show();
            } else {
                this._nowcastBox.remove_style_class_name('regenschirm-nowcast-rain');
                this._nowcastIcon.hide();
            }
            this._nowcastBox.show();
        } else {
            this._nowcastBox.hide();
        }

        // 5-hour forecast grid
        this._forecastGrid.destroy_all_children();
        if (hourly.slots.length > 0) {
            const layout = this._forecastGrid.layout_manager;
            const anyProb = hourly.slots.some(s => s.precipProb !== null);
            hourly.slots.forEach((slot, col) => {
                const time = new St.Label({
                    style_class: 'weather-forecast-time',
                    text: slot.time,
                    x_align: Clutter.ActorAlign.CENTER,
                });
                const icon = this._icon(slot.icon, 22);
                icon.add_style_class_name('weather-forecast-icon');
                icon.x_align = Clutter.ActorAlign.CENTER;
                icon.x_expand = true;
                const temp = new St.Label({
                    style_class: 'weather-forecast-temp',
                    text: Logic.formatShortTemp(slot.temperature, tempUnit),
                    x_align: Clutter.ActorAlign.CENTER,
                });
                time.clutter_text.ellipsize = Pango.EllipsizeMode.NONE;
                temp.clutter_text.ellipsize = Pango.EllipsizeMode.NONE;

                layout.attach(time, col, 0, 1, 1);
                layout.attach(icon, col, 1, 1, 1);
                layout.attach(temp, col, 2, 1, 1);

                if (anyProb) {
                    const prob = new St.Label({
                        style_class: slot.precipProb !== null
                            ? 'regenschirm-forecast-prob'
                            : 'regenschirm-forecast-prob-empty',
                        text: slot.precipProb !== null ? `${slot.precipProb} %` : '–',
                        x_align: Clutter.ActorAlign.CENTER,
                    });
                    prob.clutter_text.ellipsize = Pango.EllipsizeMode.NONE;
                    layout.attach(prob, col, 3, 1, 1);
                }
            });
            this._forecastGrid.show();
        } else {
            this._forecastGrid.hide();
        }

        // Contextual footer: sunrise/sunset + UV/AQI/Pollen only when elevated
        const meta = Logic.buildMetaLine(snapshot, nowMs, lang);
        if (meta) {
            if (meta.sun) {
                this._sunIcon.icon_name = meta.sun.icon;
                this._sunLabel.text = meta.sun.text;
                this._sunBox.show();
            } else {
                this._sunBox.hide();
            }

            this._badgesBox.destroy_all_children();
            for (const badge of [meta.uv, meta.aqi, meta.pollen]) {
                if (!badge)
                    continue;
                const box = new St.BoxLayout({
                    style_class: `regenschirm-badge regenschirm-badge-${badge.level}`,
                    y_align: Clutter.ActorAlign.CENTER,
                });
                const dot = new St.Widget({
                    style_class: `regenschirm-badge-dot regenschirm-badge-dot-${badge.level}`,
                    y_align: Clutter.ActorAlign.CENTER,
                });
                const label = new St.Label({
                    style_class: 'regenschirm-badge-label',
                    text: badge.text,
                    y_align: Clutter.ActorAlign.CENTER,
                });
                box.add_child(dot);
                box.add_child(label);
                this._badgesBox.add_child(box);
            }
            this._badgesBox.visible = this._badgesBox.get_n_children() > 0;
            this._metaBox.show();
        } else {
            this._metaBox.hide();
        }
    }

    _showStatus(text) {
        this.remove_style_class_name('rs-civil-alert');
        this._setWeatherBackground(null);
        this._heroBox.hide();
        this._alertBox.hide();
        this._stormBox.hide();
        this._nowcastBox.hide();
        this._forecastGrid.hide();
        this._metaBox.hide();
        this._statusLabel.text = text;
        this._statusLabel.show();
    }

    destroy() {
        this._destroyed = true;
        this._fetchGen++;

        if (this._reloadTimerId) {
            GLib.source_remove(this._reloadTimerId);
            this._reloadTimerId = 0;
        }
        this._stopRefreshTimer();
        for (const m of this._monitors)
            m.cancel();
        this._monitors = [];

        this._stopGeoclue();
        this._gclue = null;

        if (this._locationSettings && this._locationSettingsId) {
            this._locationSettings.disconnect(this._locationSettingsId);
            this._locationSettingsId = 0;
        }
        this._locationSettings = null;

        if (this._cancellable) {
            this._cancellable.cancel();
            this._cancellable = null;
        }

        super.destroy();
    }
});

/**
 * Extension lifecycle: hide GNOME's built-in WeatherSection and insert the
 * Regenschirm actor in its place. disable() restores the built-in widget and
 * destroy() on the actor releases timers, monitors, GeoClue and D-Bus calls.
 */
export default class RegenschirmExtension extends Extension {
    enable() {
        const dateMenu = Main.panel.statusArea.dateMenu;
        this._origWeather = dateMenu?._weatherItem ?? null;
        const parent = this._origWeather?.get_parent() ?? dateMenu?._displaysSection?.child ?? null;
        if (!parent)
            return;

        // Construct the replacement before touching the built-in widget: if
        // construction throws, enable() fails without leaving GNOME's weather hidden.
        this._widget = new RegenschirmSection(this.path);

        if (this._origWeather) {
            this._origWeather.hide();
            // GNOME Shell's WeatherSection._sync() flips visible back to true on updates.
            this._origVisibleId = this._origWeather.connect('notify::visible', () => {
                if (this._origWeather?.visible)
                    this._origWeather.hide();
            });
            parent.insert_child_above(this._widget, this._origWeather);
        } else {
            parent.add_child(this._widget);
        }
    }

    disable() {
        if (this._origWeather && this._origVisibleId) {
            this._origWeather.disconnect(this._origVisibleId);
            this._origVisibleId = 0;
        }
        if (this._widget) {
            this._widget.destroy();
            this._widget = null;
        }
        if (this._origWeather) {
            if (typeof this._origWeather._sync === 'function')
                this._origWeather._sync();
            else
                this._origWeather.show();
            this._origWeather = null;
        }
    }
}
