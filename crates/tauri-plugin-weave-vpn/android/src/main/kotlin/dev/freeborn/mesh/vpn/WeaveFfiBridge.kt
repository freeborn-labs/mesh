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

data class WeaveEngineStatus(
    val tunActive: Boolean,
    val relayEnabled: Boolean,
    val estimatedMemoryBytes: Long,
    val memoryCeilingBytes: Long,
)

interface WeaveEngineBridge {
    fun configureRelay(endpoint: String?)
    fun setRelayMode(enabled: Boolean)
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
