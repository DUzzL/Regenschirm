/**
 * Feeds Android platform locale, 12/24-hour clock and time zone into the Rust
 * core on every FFI call. The core renders all localized strings and clock
 * times, so Compose code never formats dates, numbers or units itself.
 */
package io.github.bartkrauler.regenschirm.core

import android.content.Context
import android.text.format.DateFormat
import java.util.Locale
import java.util.TimeZone

/** Platform facts the Rust core needs for language, clock and time zone. */
object SystemLocale {
    /** ISO language code of the first system locale (e.g. "de", "fr", "nb"). */
    fun systemLanguage(context: Context): String = currentLanguage(context)

    private fun currentLanguage(context: Context): String {
        val config = context.resources.configuration
        return config.locales.get(0)?.language ?: Locale.getDefault().language
    }

    fun isClock12h(context: Context): Boolean = !DateFormat.is24HourFormat(context)

    fun localTimezoneId(): String = TimeZone.getDefault().id ?: "Etc/UTC"
}
