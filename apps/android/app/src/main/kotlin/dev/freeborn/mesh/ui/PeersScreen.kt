package dev.freeborn.mesh.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import dev.freeborn.mesh.PeerInfo

@Composable
fun PeersScreen(
    peers: List<PeerInfo>,
    onPair: (String) -> Unit,
    onRename: (String, String) -> Unit,
    onRemove: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    var pairingInput by remember { mutableStateOf("") }

    Column(
        modifier = modifier
            .fillMaxSize()
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text("Peers", style = MaterialTheme.typography.headlineSmall)
        OutlinedTextField(
            value = pairingInput,
            onValueChange = { pairingInput = it },
            label = { Text("Pairing URI or code") },
            modifier = Modifier.fillMaxWidth(),
        )
        Button(
            onClick = {
                if (pairingInput.isNotBlank()) {
                    onPair(pairingInput)
                    pairingInput = ""
                }
            },
            modifier = Modifier.fillMaxWidth(),
        ) {
            Text("Pair Peer")
        }
        LazyColumn(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            items(peers, key = { it.id }) { peer ->
                Card(modifier = Modifier.fillMaxWidth()) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(12.dp),
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Column {
                            Text(peer.displayName, style = MaterialTheme.typography.titleMedium)
                            Text(
                                "${if (peer.online) "Online" else "Offline"} · ${if (peer.viaRelay) "Relay" else "Direct"}",
                                style = MaterialTheme.typography.bodySmall,
                            )
                        }
                        Row {
                            TextButton(onClick = { onRename(peer.id, peer.displayName) }) {
                                Text("Rename")
                            }
                            TextButton(onClick = { onRemove(peer.id) }) {
                                Text("Remove")
                            }
                        }
                    }
                }
            }
        }
    }
}
