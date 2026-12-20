/**
 * Watch-only Material 3 color scheme and weather/tone derivations. The scheme
 * is intentionally dark to match the watch UI; tile tints mirror the phone's
 * metric cards and hero gradients key off the core weather icon key.
 */
package io.github.bartkrauler.regenschirm.wear

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.compositeOver
import androidx.wear.compose.material3.ColorScheme
import uniffi.regenschirm_ffi.FfiMetricTile

/** Deep night palette with weather-friendly accents; shared by home and detail screens. */
internal val WearColorScheme = ColorScheme(
    primary = Color(0xFF7CC4FF),
    onPrimary = Color(0xFF003258),
    primaryDim = Color(0xFF5FA8E0),
    primaryContainer = Color(0xFF123A5C),
    onPrimaryContainer = Color(0xFFD4ECFF),
    secondary = Color(0xFF7FE0C4),
    onSecondary = Color(0xFF003829),
    secondaryDim = Color(0xFF5ABFA6),
    secondaryContainer = Color(0xFF0D3D32),
    onSecondaryContainer = Color(0xFFC9F7E8),
    tertiary = Color(0xFFFFD18A),
    onTertiary = Color(0xFF442B00),
    tertiaryDim = Color(0xFFD8A858),
    tertiaryContainer = Color(0xFF4A3508),
    onTertiaryContainer = Color(0xFFFFE7C2),
    surfaceContainerLow = Color(0xFF10161E),
    surfaceContainer = Color(0xFF151C26),
    surfaceContainerHigh = Color(0xFF1C2633),
    onSurface = Color(0xFFE8F1FA),
    onSurfaceVariant = Color(0xFFA9B8C8),
    outline = Color(0xFF3A4858),
    outlineVariant = Color(0xFF2A3644),
    background = Color(0xFF070B12),
    onBackground = Color(0xFFE8F1FA),
    error = Color(0xFFFFB4AB),
    errorDim = Color(0xFFD68A82),
    errorContainer = Color(0xFF4A1715),
    onError = Color(0xFF690005),
    onErrorContainer = Color(0xFFFFDAD6),
)

internal fun tileToneColor(tile: FfiMetricTile): Color? {
    val rgb = io.github.bartkrauler.regenschirm.core.parseHexRgb(tile.toneHex) ?: return null
    return Color(
        red = ((rgb shr 16) and 0xFF) / 255f,
        green = ((rgb shr 8) and 0xFF) / 255f,
        blue = (rgb and 0xFF) / 255f,
    )
}

/** Solid tinted card background matching the phone/desktop metric tiles. */
internal fun tileContainerColor(tile: FfiMetricTile, base: Color): Color {
    val tone = tileToneColor(tile) ?: return base
    val alpha = ((tile.toneAlpha ?: 0.16f) + 0.04f).coerceIn(0.08f, 0.34f)
    return tone.copy(alpha = alpha).compositeOver(base)
}

internal data class HeroTheme(val top: Color, val bottom: Color, val accent: Color)

/** Weather-aware hero tint; bottom blends into the shared app background. */
internal fun heroTheme(icon: String?): HeroTheme = when (icon) {
    "clear-day", "partly-cloudy-day" ->
        HeroTheme(Color(0xFF2C5678), Color(0xFF0A1018), Color(0xFFFFD18A))
    "clear-night", "partly-cloudy-night" ->
        HeroTheme(Color(0xFF1C2E5C), Color(0xFF080B14), Color(0xFF9DC4FF))
    "rain", "sleet" ->
        HeroTheme(Color(0xFF16405F), Color(0xFF080D14), Color(0xFF7CC4FF))
    "snow" ->
        HeroTheme(Color(0xFF2B4A63), Color(0xFF0A1118), Color(0xFFBFE6FF))
    "thunderstorm", "hail" ->
        HeroTheme(Color(0xFF3A2D68), Color(0xFF0A0B14), Color(0xFFD7B8FF))
    "fog" ->
        HeroTheme(Color(0xFF33414E), Color(0xFF0A1016), Color(0xFFC7D3DE))
    "wind" ->
        HeroTheme(Color(0xFF1F4A4E), Color(0xFF080F12), Color(0xFF7FE0C4))
    else ->
        HeroTheme(Color(0xFF263645), Color(0xFF080C12), Color(0xFF9CC7EA))
}
