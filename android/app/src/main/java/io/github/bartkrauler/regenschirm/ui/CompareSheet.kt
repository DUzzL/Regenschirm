/**
 * Comparison sheet for saved places, backed by the core's `comparePlaces`
 * (fetched fresh via [WeatherViewModel.loadComparisons] when opened).
 */
package io.github.bartkrauler.regenschirm.ui

import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import io.github.bartkrauler.regenschirm.core.weatherIconRes
import io.github.bartkrauler.regenschirm.widget.shortTemp
import uniffi.regenschirm_ffi.FfiPlaceComparison

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun CompareSheet(viewModel: WeatherViewModel, onDismiss: () -> Unit) {
    val tr = viewModel::tr
    val loading by viewModel.compareLoading.collectAsState()
    val rows by viewModel.comparisons.collectAsState()
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    LaunchedEffect(Unit) { viewModel.loadComparisons() }

    ModalBottomSheet(onDismissRequest = onDismiss, sheetState = sheetState) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 16.dp, vertical = 8.dp)
                .navigationBarsPadding(),
        ) {
            Text(text = tr("Compare places"), style = MaterialTheme.typography.titleLarge)
            Spacer(modifier = Modifier.height(12.dp))
            if (rows == null && loading) {
                Text(text = tr("Loading…"), style = MaterialTheme.typography.bodyMedium)
            } else if (rows.isNullOrEmpty()) {
                Text(text = tr("No saved places"), style = MaterialTheme.typography.bodyMedium)
            } else {
                rows!!.forEachIndexed { index, place ->
                    if (index > 0) HorizontalDivider(modifier = Modifier.padding(vertical = 10.dp))
                    PlaceCompareRow(place, tr)
                }
            }
            Spacer(modifier = Modifier.height(16.dp))
        }
    }
}

@Composable
private fun PlaceCompareRow(place: FfiPlaceComparison, tr: (String) -> String) {
    Column(modifier = Modifier.fillMaxWidth()) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Icon(
                painter = painterResource(weatherIconRes(place.icon)),
                contentDescription = null,
                modifier = Modifier.size(28.dp),
                tint = Color.Unspecified,
            )
            Spacer(modifier = Modifier.width(10.dp))
            Column(modifier = Modifier.weight(1f)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(
                        text = place.name,
                        style = MaterialTheme.typography.titleMedium,
                        fontWeight = FontWeight.SemiBold,
                    )
                    if (place.alertCount > 0u) {
                        Spacer(modifier = Modifier.width(8.dp))
                        val badgeColor = when {
                            place.hasCivilAlert -> MaterialTheme.colorScheme.error
                            place.maxAlertSeverity == "extreme" -> Color(0xFFE01B24)
                            place.maxAlertSeverity == "severe" -> Color(0xFFFF7800)
                            place.maxAlertSeverity == "moderate" -> Color(0xFFF6D32D)
                            else -> Color(0xFF3584E4)
                        }
                        Surface(
                            shape = RoundedCornerShape(50),
                            color = badgeColor.copy(alpha = 0.28f),
                            modifier = Modifier.semantics {
                                contentDescription = "${place.alertCount} · ${tr("Warnings")}"
                            },
                        ) {
                            Text(
                                text = place.alertCount.toString(),
                                style = MaterialTheme.typography.labelSmall,
                                fontWeight = FontWeight.Bold,
                                modifier = Modifier.padding(horizontal = 8.dp, vertical = 2.dp),
                            )
                        }
                    }
                }
                val sub = listOfNotNull(place.tempText, place.condition).joinToString(" · ")
                if (sub.isNotBlank()) {
                    Text(
                        text = sub,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
        }
        if (place.days.isNotEmpty()) {
            Spacer(modifier = Modifier.height(8.dp))
            Row(
                modifier = Modifier.horizontalScroll(rememberScrollState()),
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                place.days.forEach { day ->
                    Column(horizontalAlignment = Alignment.CenterHorizontally, modifier = Modifier.width(58.dp)) {
                        Text(
                            text = day.weekday,
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        Icon(
                            painter = painterResource(weatherIconRes(day.icon)),
                            contentDescription = null,
                            modifier = Modifier.size(22.dp),
                            tint = Color.Unspecified,
                        )
                        val high = shortTemp(day.tmaxText)
                        val low = shortTemp(day.tminText)
                        Text(text = "$high / $low", style = MaterialTheme.typography.labelSmall)
                        day.precipText?.let { precip ->
                            Text(
                                text = precip,
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    }
                }
            }
        }
    }
}
