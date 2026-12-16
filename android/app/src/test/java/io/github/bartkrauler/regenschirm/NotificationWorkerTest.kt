package io.github.bartkrauler.regenschirm

import android.content.Context
import androidx.test.core.app.ApplicationProvider
import androidx.work.ListenableWorker
import androidx.work.WorkInfo
import androidx.work.WorkManager
import androidx.work.testing.TestListenableWorkerBuilder
import androidx.work.testing.WorkManagerTestInitHelper
import org.junit.Before
import io.github.bartkrauler.regenschirm.core.NotificationScheduler
import io.github.bartkrauler.regenschirm.core.WeatherCheckWorker
import io.github.bartkrauler.regenschirm.core.defaultFfiSettings
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class NotificationWorkerTest {

    @Before
    fun setUp() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        WorkManagerTestInitHelper.initializeTestWorkManager(context)
    }

    @Test
    fun syncSchedulesOnlyWhenNotificationsAreOn() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val manager = WorkManager.getInstance(context)
        fun activeChecks() = manager.getWorkInfosForUniqueWork("weather-check").get()
            .count { it.state == WorkInfo.State.ENQUEUED }

        val off = defaultFfiSettings()
        NotificationScheduler.sync(context, off)
        assertEquals(0, activeChecks())

        NotificationScheduler.sync(context, off.copy(notifyWarnings = true))
        assertEquals(1, activeChecks())

        NotificationScheduler.sync(context, off.copy(notifyPollen = true))
        assertEquals(1, activeChecks())

        NotificationScheduler.sync(context, off)
        assertEquals(0, activeChecks())
        assertTrue(manager.getWorkInfosForUniqueWork("weather-check").get().isEmpty() ||
            manager.getWorkInfosForUniqueWork("weather-check").get().none { it.state == WorkInfo.State.ENQUEUED })
    }

    @Test
    fun doWorkSucceedsWhenNotificationsAreOff() = runBlocking {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val worker = TestListenableWorkerBuilder<WeatherCheckWorker>(context).build()
        val result = worker.doWork()
        assertEquals(ListenableWorker.Result.success(), result)
    }
}
