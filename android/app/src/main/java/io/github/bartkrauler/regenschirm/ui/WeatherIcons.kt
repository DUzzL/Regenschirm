package io.github.bartkrauler.regenschirm.ui

import io.github.bartkrauler.regenschirm.core.parseHexRgb

/** `#rrggbb` from the core tone mapping to a Compose color. */
fun hexColor(hex: String?): androidx.compose.ui.graphics.Color? {
    val rgb = parseHexRgb(hex) ?: return null
    return androidx.compose.ui.graphics.Color(
        red = ((rgb shr 16) and 0xFF) / 255f,
        green = ((rgb shr 8) and 0xFF) / 255f,
        blue = (rgb and 0xFF) / 255f,
    )
}
