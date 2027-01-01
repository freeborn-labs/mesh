package dev.freeborn.mesh

import android.app.Activity
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.ChatBubbleOutline
import androidx.compose.material.icons.filled.Dashboard
import androidx.compose.material.icons.filled.Groups
import androidx.compose.material.icons.filled.Hub
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material3.Icon
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.viewmodel.compose.viewModel
import dev.freeborn.mesh.ui.FreebornMeshTheme
import dev.freeborn.mesh.ui.MessagesScreen
import dev.freeborn.mesh.ui.OverviewScreen
import dev.freeborn.mesh.ui.PeersScreen
import dev.freeborn.mesh.ui.RelayScreen
import dev.freeborn.mesh.ui.SettingsScreen

enum class MeshTab(val label: String, val icon: ImageVector) {
    OVERVIEW("Overview", Icons.Default.Dashboard),
    PEERS("Peers", Icons.Default.Groups),
    MESSAGES("Messages", Icons.Default.ChatBubbleOutline),
    RELAY("Relay", Icons.Default.Hub),
    SETTINGS("Settings", Icons.Default.Settings),
}

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContent {
            FreebornMeshTheme {
                val vm: MeshViewModel = viewModel()
                val uiState by vm.state.collectAsState()
                val context = LocalContext.current
                var activeTab by remember { mutableStateOf(MeshTab.OVERVIEW) }

                val vpnPermissionLauncher = rememberLauncherForActivityResult(
                    contract = ActivityResultContracts.StartActivityForResult(),
                ) { result ->
                    if (result.resultCode == Activity.RESULT_OK) {
                        vm.startTunnel(context)
                    }
                }

                Scaffold(
                    bottomBar = {
                        NavigationBar {
                            MeshTab.entries.forEach { tab ->
                                NavigationBarItem(
                                    selected = activeTab == tab,
                                    onClick = { activeTab = tab },
                                    icon = { Icon(tab.icon, contentDescription = tab.label) },
                                    label = { Text(tab.label) },
                                )
                            }
                        }
                    },
                ) { innerPadding ->
                    val modifier = Modifier.padding(innerPadding)
                    when (activeTab) {
                        MeshTab.OVERVIEW -> OverviewScreen(
                            state = uiState,
                            onToggleTunnel = {
                                if (uiState.status.tunnelRunning) {
                                    vm.stopTunnel(context)
                                } else {
                                    val intent = vm.prepareVpnIntent(context)
                                    if (intent != null) {
                                        vpnPermissionLauncher.launch(intent)
                                    } else {
                                        vm.startTunnel(context)
                                    }
                                }
                            },
                            modifier = modifier,
                        )
                        MeshTab.PEERS -> PeersScreen(
                            peers = uiState.peers,
                            onPair = vm::pairPeer,
                            onRename = vm::renamePeer,
                            onRemove = vm::removePeer,
                            modifier = modifier,
                        )
                        MeshTab.MESSAGES -> MessagesScreen(
                            peers = uiState.peers,
                            selectedPeerId = uiState.selectedPeerId,
                            messages = uiState.messages,
                            onSelectPeer = vm::selectPeer,
                            onSend = vm::sendMessage,
                            onClear = { vm.clearMessages(uiState.selectedPeerId) },
                            modifier = modifier,
                        )
                        MeshTab.RELAY -> RelayScreen(
                            relayEnabled = uiState.status.relayModeEnabled,
                            onToggleRelay = vm::setRelayMode,
                            modifier = modifier,
                        )
                        MeshTab.SETTINGS -> SettingsScreen(
                            state = uiState,
                            onStorageModeChange = vm::setStorageMode,
                            onClearAllMessages = { vm.clearMessages(null) },
                            modifier = modifier,
                        )
                    }
                }
            }
        }
    }
}
