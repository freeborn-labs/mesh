package dev.freeborn.mesh.vpn

/**
 * Isolated `root` flavor implementation delegating to [RootDaemonDetector].
 */
object DaemonProbe {
    @JvmStatic
    fun isAvailable(): Boolean = RootDaemonDetector.isDaemonSocketAvailable()
}
