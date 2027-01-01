package dev.freeborn.mesh.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import dev.freeborn.mesh.BuildConfig
import dev.freeborn.mesh.MeshUiState

@Composable
fun OverviewScreen(
    state: MeshUiState,
    onToggleTunnel: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Column(
        modifier = modifier
            .fillMaxSize()
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text("Freeborn Mesh", style = MaterialTheme.typography.headlineMedium)
        Card(modifier = Modifier.fillMaxWidth()) {
            Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(
                    text = if (state.status.tunnelRunning) "Tunnel: Active" else "Tunnel: Stopped",
                    style = MaterialTheme.typography.titleMedium,
                )
                Text("Mode: ${if (state.status.relayModeEnabled) "Relay (Fail-Closed)" else "Direct P2P"}")
                Text("Backend: ${state.backendLabel}")
                Text("Distribution: ${BuildConfig.DISTRIBUTION_FLAVOR}")
                Text("Local ID: ${state.status.localIdentity}")
                Text("Peers: ${state.status.onlinePeerCount} / ${state.status.peerCount} online")
            }
        }
        Button(onClick = onToggleTunnel, modifier = Modifier.fillMaxWidth()) {
            Text(if (state.status.tunnelRunning) "Stop Tunnel" else "Start Tunnel")
        }
        state.lastError?.let {
            Text(text = it, color = MaterialTheme.colorScheme.error)
        }
    }
}
