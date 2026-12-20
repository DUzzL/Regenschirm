/**
 * Entry point of the standalone Wear OS app. Hosts [RegenschirmWearApp] with
 * a single [WearViewModel] and forwards resume events so stale sources can
 * refresh when the watch screen comes back to the foreground.
 */
package io.github.bartkrauler.regenschirm.wear

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.viewModels

class MainActivity : ComponentActivity() {

    private val viewModel: WearViewModel by viewModels()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContent {
            RegenschirmWearApp(viewModel)
        }
    }

    override fun onResume() {
        super.onResume()
        viewModel.onResume()
    }
}
