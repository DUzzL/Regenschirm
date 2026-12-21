package io.github.bartkrauler.regenschirm

import io.github.bartkrauler.regenschirm.ui.sunProgress
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.time.OffsetDateTime

class SunProgressTest {
    private fun at(ts: String) = OffsetDateTime.parse(ts)

    @Test
    fun sunProgressTracksDayAndNight() {
        val sr = "2026-06-15T06:00:00+02:00"
        val ss = "2026-06-15T18:00:00+02:00"

        val (noon, noonDay) = sunProgress(sr, ss, at("2026-06-15T12:00:00+02:00"))!!
        assertTrue(noonDay)
        assertEquals(0.5, noon, 1e-6)

        val (rise, riseDay) = sunProgress(sr, ss, at("2026-06-15T06:00:00+02:00"))!!
        assertTrue(riseDay)
        assertEquals(0.25, rise, 1e-6)

        val (set, setDay) = sunProgress(sr, ss, at("2026-06-15T18:00:00+02:00"))!!
        assertTrue(setDay)
        assertEquals(0.75, set, 1e-6)

        val (night, nightDay) = sunProgress(sr, ss, at("2026-06-15T03:00:00+02:00"))!!
        assertFalse(nightDay)
        assertEquals(0.125, night, 1e-6)

        val (late, lateDay) = sunProgress(sr, ss, at("2026-06-15T21:00:00+02:00"))!!
        assertFalse(lateDay)
        assertEquals(0.875, late, 1e-6)
    }

    @Test
    fun sunProgressHandlesDstFallBackMorning() {
        // 2026-10-25 00:30 CEST is 2026-10-24T23:30+01:00 in the post-switch sunrise offset.
        val sr = "2026-10-25T06:49:38+01:00"
        val ss = "2026-10-25T16:50:24+01:00"
        val now = at("2026-10-25T00:30:00+02:00")
        val (p, day) = sunProgress(sr, ss, now)!!
        assertFalse(day)
        assertTrue("pre-sunrise position must stay left of sunrise: $p", p < 0.25)
    }

    @Test
    fun sunProgressRejectsMissingOrInvalidTimes() {
        assertNull(sunProgress(null, null, at("2026-06-15T12:00:00+02:00")))
        assertNull(sunProgress("not-a-time", "2026-06-15T18:00:00+02:00", at("2026-06-15T12:00:00+02:00")))
        assertNull(sunProgress("2026-06-15T18:00:00+02:00", "2026-06-15T06:00:00+02:00", at("2026-06-15T12:00:00+02:00")))
    }
}
