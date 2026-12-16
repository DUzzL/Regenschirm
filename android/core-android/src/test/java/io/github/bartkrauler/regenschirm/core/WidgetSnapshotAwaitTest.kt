package io.github.bartkrauler.regenschirm.core

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class WidgetSnapshotAwaitTest {
    private fun testScope() = CoroutineScope(SupervisorJob() + Dispatchers.Default)

    @Test
    fun freshCacheSkipsFetchAndTimeoutCallback() = runBlocking {
        var loads = 0
        var timeouts = 0
        val value = awaitSnapshotValue(
            timeoutMs = 500,
            onTimeout = { timeouts++ },
            cached = { "cached" },
            isFresh = { true },
            scope = testScope(),
            coordinator = SingleFlightRefresh(),
        ) {
            loads += 1
            "fresh" to true
        }
        assertEquals("cached", value)
        assertEquals(0, loads)
        assertEquals(0, timeouts)
    }

    @Test
    fun fastColdFetchReturnsFreshSnapshotWithoutTimeoutCallback() = runBlocking {
        var cache: String? = null
        var fresh = false
        var timeouts = 0
        val value = awaitSnapshotValue(
            timeoutMs = 2_000,
            onTimeout = { timeouts++ },
            cached = { cache },
            isFresh = { fresh },
            scope = testScope(),
            coordinator = SingleFlightRefresh(),
        ) {
            cache = "fresh"
            fresh = true
            cache to true
        }
        assertEquals("fresh", value)
        assertEquals(0, timeouts)
    }

    @Test
    fun stalledFetchReturnsCachedSnapshotAndFiresTimeoutCallbackOnce() = runBlocking {
        val gate = CompletableDeferred<Unit>()
        val timeoutFired = CompletableDeferred<Unit>()
        var timeouts = 0
        var cache = "old"
        var fresh = false
        val scope = testScope()
        val coordinator = SingleFlightRefresh()
        val value = awaitSnapshotValue(
            timeoutMs = 50,
            onTimeout = {
                timeouts += 1
                timeoutFired.complete(Unit)
            },
            cached = { cache },
            isFresh = { fresh },
            scope = scope,
            coordinator = coordinator,
        ) {
            gate.await()
            cache = "new"
            fresh = true
            cache to true
        }
        assertEquals("old", value)
        assertEquals(0, timeouts)
        gate.complete(Unit)
        withTimeout(2_000) { timeoutFired.await() }
        assertEquals(1, timeouts)
        assertEquals("new", cache)
    }

    @Test
    fun failedFetchDoesNotFireTimeoutCallback() = runBlocking {
        var timeouts = 0
        val value = awaitSnapshotValue(
            timeoutMs = 2_000,
            onTimeout = { timeouts++ },
            cached = { null },
            isFresh = { false },
            scope = testScope(),
            coordinator = SingleFlightRefresh(),
        ) {
            null to false
        }
        assertNull(value)
        assertEquals(0, timeouts)
    }

    @Test
    fun concurrentCallersShareOneFetch() = runBlocking {
        var loads = 0
        var cache: String? = null
        val gate = CompletableDeferred<Unit>()
        val scope = testScope()
        val coordinator = SingleFlightRefresh()
        val first = async(Dispatchers.Default, CoroutineStart.UNDISPATCHED) {
            awaitSnapshotValue(
                timeoutMs = 2_000,
                onTimeout = null,
                cached = { cache },
                isFresh = { false },
                scope = scope,
                coordinator = coordinator,
            ) {
                loads += 1
                gate.await()
                cache = "one"
                cache to true
            }
        }
        val second = async(Dispatchers.Default, CoroutineStart.UNDISPATCHED) {
            awaitSnapshotValue(
                timeoutMs = 2_000,
                onTimeout = null,
                cached = { cache },
                isFresh = { false },
                scope = scope,
                coordinator = coordinator,
            ) {
                loads += 1
                gate.await()
                cache = "two"
                cache to true
            }
        }
        gate.complete(Unit)
        val firstValue = first.await()
        val secondValue = second.await()
        assertEquals(firstValue, secondValue)
        assertEquals(1, loads)
    }
}
