package dev.freeborn.mesh.vpn

/**
 * Store-safe `stock` flavor implementation. Always returns `false`.
 */
object DaemonProbe {
    @JvmStatic
    fun isAvailable(): Boolean = false
}
