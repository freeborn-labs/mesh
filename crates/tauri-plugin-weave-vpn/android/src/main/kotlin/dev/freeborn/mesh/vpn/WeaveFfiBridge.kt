package dev.freeborn.mesh.vpn

/**
 * Lightweight JVM contract mirroring `crates/weave-ffi/bindings/weave_ffi.udl`.
 *
 * Replace or back this shim with the UniFFI-generated Kotlin bindings produced by
 * `crates/weave-ffi/bindings/generate-bindings.sh` (package `uniffi.weave_ffi`).
 */
interface WeaveSocketProtector {
    fun protectRawFd(fd: Int)
}

enum class WeaveStorageMode {
    ENCRYPTED,
    RAM_ONLY,
    UNENCRYPTED;

    companion object {
        fun fromWire(value: String?): WeaveStorageMode = when (value?.lowercase()) {
            "ramonly", "ram_only", "ram-only" -> RAM_ONLY
            "unencrypted" -> UNENCRYPTED
            else -> ENCRYPTED
        }
    }
}

data class WeaveEngineStatus(
    val localPeerId: String = "",
    val pairedPeerCount: Int = 0,
    val relayEnabled: Boolean,
    val relayConfigured: Boolean = false,
    val tunnelActive: Boolean,
    val storageMode: WeaveStorageMode = WeaveStorageMode.ENCRYPTED,
    val workerThreads: Int = 1,
    val estimatedMemoryBytes: Long,
    val memoryCeilingBytes: Long,
)

interface WeaveEngineBridge {
    fun configureRelay(endpoint: String?): WeaveEngineStatus
    fun setRelayMode(enabled: Boolean): WeaveEngineStatus
    fun startTunnel(tunFd: Int): WeaveEngineStatus
    fun stopTunnel(): WeaveEngineStatus
    fun getStatus(): WeaveEngineStatus
}

/**
 * Default bridge factory. When UniFFI bindings (`libweave_ffi.so` + generated Kotlin)
 * are bundled, wire `WeaveEngine.init(stateDir, storageMode, protector)` here.
 */
object WeaveFfiLoader {
    const val DEFAULT_TUN_MTU: Int = 1280
    const val IOS_NE_MEMORY_CEILING_BYTES: Long = 50L * 1024L * 1024L

    @Volatile
    var factory: ((stateDir: String, storageMode: String, protector: WeaveSocketProtector) -> WeaveEngineBridge)? = null
}
