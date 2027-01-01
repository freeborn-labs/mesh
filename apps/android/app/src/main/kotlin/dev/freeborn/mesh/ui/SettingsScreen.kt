package dev.freeborn.mesh.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.FilterChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import dev.freeborn.mesh.BuildConfig
import dev.freeborn.mesh.MeshUiState
import dev.freeborn.mesh.StorageMode

@Composable
fun SettingsScreen(
    state: MeshUiState,
    onStorageModeChange: (StorageMode) -> Unit,
    onClearAllMessages: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Column(
        modifier = modifier
            .fillMaxSize()
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text("Settings", style = MaterialTheme.typography.headlineSmall)
        Card(modifier = Modifier.fillMaxWidth()) {
            Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text("Message Storage Mode", style = MaterialTheme.typography.titleMedium)
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    StorageMode.entries.forEach { mode ->
                        FilterChip(
                            selected = state.storageMode == mode,
                            onClick = { onStorageModeChange(mode) },
                            label = { Text(mode.name) },
                        )
                    }
                }
            }
        }
        Card(modifier = Modifier.fillMaxWidth()) {
            Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text("Build Info", style = MaterialTheme.typography.titleMedium)
                Text("Flavor: ${BuildConfig.DISTRIBUTION_FLAVOR}")
                Text("Backend: ${state.backendLabel}")
                Text("Version: ${BuildConfig.VERSION_NAME}")
            }
        }
        Button(onClick = onClearAllMessages, modifier = Modifier.fillMaxWidth()) {
            Text("Clear All Messages")
        }
    }
}
