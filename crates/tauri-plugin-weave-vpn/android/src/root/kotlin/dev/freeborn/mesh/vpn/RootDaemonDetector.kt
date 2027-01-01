package dev.freeborn.mesh.vpn

import android.net.LocalSocket
import android.net.LocalSocketAddress
import java.io.File

/**
 * Isolated `root` flavor detector for the Magisk / KernelSU / APatch module daemon.
 *
 * This file lives strictly under `android/src/root/` and is excluded from the
 * store-safe `stock` flavor (`android/src/main/`).
 */
object RootDaemonDetector {
    const val DAEMON_SOCKET_PATH = "/data/adb/freeborn-mesh/meshd.sock"

    @JvmStatic
    fun isDaemonSocketAvailable(): Boolean {
        val socketFile = File(DAEMON_SOCKET_PATH)
        if (!socketFile.exists()) {
            return false
        }
        return try {
            LocalSocket().use { socket ->
                socket.connect(
                    LocalSocketAddress(
                        DAEMON_SOCKET_PATH,
                        LocalSocketAddress.Namespace.FILESYSTEM,
                    ),
                )
                true
            }
        } catch (_: Throwable) {
            false
        }
    }
}
