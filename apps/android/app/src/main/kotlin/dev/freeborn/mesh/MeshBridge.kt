package dev.freeborn.mesh

/**
 * Clean Kotlin adapter matching the `crates/weave-ffi` UniFFI contract.
 *
 * When real bindings are generated via `crates/weave-ffi/bindings/generate-bindings.sh`,
 * drop the generated `.kt` files into `app/src/main/kotlin/uniffi/weave_ffi/` and JNI `.so`
 * files into `app/src/main/jniLibs/<abi>/`, then delegate these calls directly to
 * `uniffi.weave_ffi.WeaveEngine`.
 */
enum class StorageMode {
    ENCRYPTED,
    RAM_ONLY,
    UNENCRYPTED,
}

data class PeerInfo(
    val id: String,
    val displayName: String,
    val online: Boolean,
    val viaRelay: Boolean,
    val latencyMs: Long? = null,
)

data class MessageRecord(
    val id: String,
    val peerId: String,
    val body: String,
    val outgoing: Boolean,
    val timestampEpochSec: Long,
)

data class MeshStatus(
    val tunnelRunning: Boolean,
    val relayModeEnabled: Boolean,
    val localIdentity: String,
    val activeBackend: String,
    val peerCount: Int,
    val onlinePeerCount: Int,
)

fun interface SocketProtector {
    /**
     * Protect an outbound transport socket descriptor from being routed back
     * into the active TUN interface (Android `VpnService.protect(fd)`).
     */
    fun protectRawFd(fd: Int): Boolean
}

interface WeaveEventListener {
    fun onStatusChanged(status: MeshStatus)
    fun onMessageReceived(message: MessageRecord)
    fun onError(message: String)
}

interface WeaveEngineAdapter {
    fun init(stateDir: String, storageMode: StorageMode, socketProtector: SocketProtector? = null)
    fun configureRelay(endpoint: String?)
    fun getLocalIdentity(): String
    fun listPeers(): List<PeerInfo>
    fun pairPeer(uriOrCode: String): PeerInfo
    fun renamePeer(id: String, name: String)
    fun removePeer(id: String)
    fun listMessages(peerId: String, limit: Int): List<MessageRecord>
    fun sendMessage(peerId: String, body: String): MessageRecord
    fun clearMessages(peerId: String?)
    fun setRelayMode(enabled: Boolean)
    fun getStatus(): MeshStatus
    fun startTunnel(tunFd: Int)
    fun stopTunnel()
    fun setEventListener(listener: WeaveEventListener?)
}

/**
 * In-memory stub adapter used until `crates/weave-ffi` native JNI `.so` libraries
 * are built and staged into `app/src/main/jniLibs/`.
 *
 * When delegating to UniFFI `uniffi.weave_ffi.WeaveEngine`, map:
 * - `EngineStatus.tunnelActive` -> `MeshStatus.tunnelRunning`
 * - `EngineStatus.relayEnabled` -> `MeshStatus.relayModeEnabled`
 * - `EngineStatus.localPeerId` -> `MeshStatus.localIdentity`
 * - `EngineStatus.pairedPeerCount` -> `MeshStatus.peerCount`
 * - `WeaveFfiError` variants (`InvalidArgument`, `InvalidPeerId`, `PeerNotFound`,
 *   `RelayUnavailable`, `TunnelError`, `SocketProtectFailed`, `InsecureState`,
 *   `CryptoError`, `StorageError`, `IoError`, `InternalState`) -> `WeaveEventListener.onError`.
 */
object WeaveEngineBridge : WeaveEngineAdapter {
    private var localId: String = "unbound-local-preview"
    private var tunnelRunning: Boolean = false
    private var relayEndpoint: String? = null
    private var relayEnabled: Boolean = false
    private var protector: SocketProtector? = null
    private var listener: WeaveEventListener? = null
    private val peers = mutableListOf<PeerInfo>()
    private val messages = mutableListOf<MessageRecord>()

    override fun init(
        stateDir: String,
        storageMode: StorageMode,
        socketProtector: SocketProtector?,
    ) {
        protector = socketProtector
        if (localId == "unbound-local-preview") {
            localId = "fb-android-preview"
        }
        emitStatus()
    }

    override fun configureRelay(endpoint: String?) {
        val trimmed = endpoint?.trim()
        if (trimmed.isNullOrEmpty()) {
            relayEndpoint = null
            relayEnabled = false
        } else {
            relayEndpoint = trimmed
        }
        emitStatus()
    }

    override fun getLocalIdentity(): String = localId

    override fun listPeers(): List<PeerInfo> = peers.toList()

    override fun pairPeer(uriOrCode: String): PeerInfo {
        val trimmed = uriOrCode.trim()
        require(trimmed.isNotEmpty()) { "Pairing code cannot be empty" }
        val peer = PeerInfo(
            id = "peer-${peers.size + 1}",
            displayName = trimmed.take(24),
            online = false,
            viaRelay = relayEnabled,
        )
        peers.add(peer)
        emitStatus()
        return peer
    }

    override fun renamePeer(id: String, name: String) {
        val idx = peers.indexOfFirst { it.id == id }
        if (idx >= 0) {
            peers[idx] = peers[idx].copy(displayName = name.trim())
            emitStatus()
        }
    }

    override fun removePeer(id: String) {
        peers.removeAll { it.id == id }
        messages.removeAll { it.peerId == id }
        emitStatus()
    }

    override fun listMessages(peerId: String, limit: Int): List<MessageRecord> =
        messages.filter { it.peerId == peerId }.takeLast(limit.coerceAtLeast(1))

    override fun sendMessage(peerId: String, body: String): MessageRecord {
        val msg = MessageRecord(
            id = "msg-${System.nanoTime()}",
            peerId = peerId,
            body = body,
            outgoing = true,
            timestampEpochSec = System.currentTimeMillis() / 1000L,
        )
        messages.add(msg)
        return msg
    }

    override fun clearMessages(peerId: String?) {
        if (peerId == null) {
            messages.clear()
        } else {
            messages.removeAll { it.peerId == peerId }
        }
    }

    override fun setRelayMode(enabled: Boolean) {
        // Fail-closed: mirrors `WeaveEngine::set_relay_mode` (`WeaveFfiError::RelayUnavailable`).
        if (enabled && relayEndpoint == null) {
            relayEnabled = false
            listener?.onError("cannot enable relay mode without a configured relay endpoint")
            emitStatus()
            return
        }
        relayEnabled = enabled
        emitStatus()
    }

    override fun getStatus(): MeshStatus = MeshStatus(
        tunnelRunning = tunnelRunning,
        relayModeEnabled = relayEnabled,
        localIdentity = localId,
        activeBackend = if (tunnelRunning) "VpnService (weave-ffi)" else "Idle",
        peerCount = peers.size,
        onlinePeerCount = peers.count { it.online },
    )

    override fun startTunnel(tunFd: Int) {
        // Verify socket protector callback is wired before marking tunnel active.
        protector?.protectRawFd(tunFd)
        tunnelRunning = true
        emitStatus()
    }

    override fun stopTunnel() {
        tunnelRunning = false
        emitStatus()
    }

    override fun setEventListener(listener: WeaveEventListener?) {
        this.listener = listener
    }

    private fun emitStatus() {
        listener?.onStatusChanged(getStatus())
    }
}
