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
import androidx.compose.material3.FilterChip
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
import dev.freeborn.mesh.MessageRecord
import dev.freeborn.mesh.PeerInfo

@Composable
fun MessagesScreen(
    peers: List<PeerInfo>,
    selectedPeerId: String?,
    messages: List<MessageRecord>,
    onSelectPeer: (String) -> Unit,
    onSend: (String) -> Unit,
    onClear: () -> Unit,
    modifier: Modifier = Modifier,
) {
    var draft by remember { mutableStateOf("") }

    Column(
        modifier = modifier
            .fillMaxSize()
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Text("Messages", style = MaterialTheme.typography.headlineSmall)
            TextButton(onClick = onClear, enabled = selectedPeerId != null) {
                Text("Clear Thread")
            }
        }
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            peers.forEach { peer ->
                FilterChip(
                    selected = peer.id == selectedPeerId,
                    onClick = { onSelectPeer(peer.id) },
                    label = { Text(peer.displayName) },
                )
            }
        }
        LazyColumn(
            modifier = Modifier.weight(1f),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            items(messages, key = { it.id }) { msg ->
                Card(modifier = Modifier.fillMaxWidth()) {
                    Column(modifier = Modifier.padding(12.dp)) {
                        Text(
                            text = if (msg.outgoing) "You" else msg.peerId,
                            style = MaterialTheme.typography.labelSmall,
                        )
                        Text(msg.body, style = MaterialTheme.typography.bodyMedium)
                    }
                }
            }
        }
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            OutlinedTextField(
                value = draft,
                onValueChange = { draft = it },
                label = { Text("Encrypted message") },
                modifier = Modifier.weight(1f),
            )
            Button(
                onClick = {
                    if (draft.isNotBlank()) {
                        onSend(draft)
                        draft = ""
                    }
                },
                enabled = selectedPeerId != null,
            ) {
                Text("Send")
            }
        }
    }
}
