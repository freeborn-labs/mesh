package dev.freeborn.mesh

import android.content.Context
import android.content.Intent
import androidx.lifecycle.ViewModel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

data class MeshUiState(
    val status: MeshStatus = MeshStatus(
        tunnelRunning = false,
        relayModeEnabled = false,
        localIdentity = "initializing",
        activeBackend = "Idle",
        peerCount = 0,
        onlinePeerCount = 0,
    ),
    val peers: List<PeerInfo> = emptyList(),
    val selectedPeerId: String? = null,
    val messages: List<MessageRecord> = emptyList(),
    val storageMode: StorageMode = StorageMode.ENCRYPTED,
    val backendLabel: String = "Android VpnService",
    val lastError: String? = null,
)

class MeshViewModel : ViewModel(), WeaveEventListener {
    private val controller: TunnelController = FlavorTunnelController()
    private val _state = MutableStateFlow(
        MeshUiState(backendLabel = controller.backendLabel()),
    )
    val state: StateFlow<MeshUiState> = _state.asStateFlow()

    init {
        WeaveEngineBridge.setEventListener(this)
        refresh()
    }

    fun refresh() {
        val selected = _state.value.selectedPeerId
        val peers = WeaveEngineBridge.listPeers()
        val effectiveSelected = selected?.takeIf { id -> peers.any { it.id == id } }
            ?: peers.firstOrNull()?.id
        _state.value = _state.value.copy(
            status = WeaveEngineBridge.getStatus(),
            peers = peers,
            selectedPeerId = effectiveSelected,
            messages = effectiveSelected?.let { WeaveEngineBridge.listMessages(it, 200) } ?: emptyList(),
            backendLabel = controller.backendLabel(),
        )
    }

    fun prepareVpnIntent(context: Context): Intent? = controller.prepareVpnIntent(context)

    fun startTunnel(context: Context) {
        controller.startTunnel(context)
        refresh()
    }

    fun stopTunnel(context: Context) {
        controller.stopTunnel(context)
        refresh()
    }

    fun pairPeer(uriOrCode: String) {
        runCatching { WeaveEngineBridge.pairPeer(uriOrCode) }
            .onSuccess { peer ->
                _state.value = _state.value.copy(selectedPeerId = peer.id, lastError = null)
                refresh()
            }
            .onFailure { err ->
                _state.value = _state.value.copy(lastError = err.message ?: "Pairing failed")
            }
    }

    fun renamePeer(id: String, name: String) {
        WeaveEngineBridge.renamePeer(id, name)
        refresh()
    }

    fun removePeer(id: String) {
        WeaveEngineBridge.removePeer(id)
        refresh()
    }

    fun selectPeer(peerId: String) {
        _state.value = _state.value.copy(
            selectedPeerId = peerId,
            messages = WeaveEngineBridge.listMessages(peerId, 200),
        )
    }

    fun sendMessage(body: String) {
        val peerId = _state.value.selectedPeerId ?: return
        val trimmed = body.trim()
        if (trimmed.isEmpty()) return
        WeaveEngineBridge.sendMessage(peerId, trimmed)
        refresh()
    }

    fun clearMessages(peerId: String? = _state.value.selectedPeerId) {
        WeaveEngineBridge.clearMessages(peerId)
        refresh()
    }

    fun setRelayMode(enabled: Boolean) {
        WeaveEngineBridge.setRelayMode(enabled)
        refresh()
    }

    fun setStorageMode(mode: StorageMode) {
        _state.value = _state.value.copy(storageMode = mode)
    }

    override fun onStatusChanged(status: MeshStatus) {
        _state.value = _state.value.copy(status = status)
    }

    override fun onMessageReceived(message: MessageRecord) {
        if (message.peerId == _state.value.selectedPeerId) {
            refresh()
        }
    }

    override fun onError(message: String) {
        _state.value = _state.value.copy(lastError = message)
    }

    override fun onCleared() {
        WeaveEngineBridge.setEventListener(null)
        super.onCleared()
    }
}
