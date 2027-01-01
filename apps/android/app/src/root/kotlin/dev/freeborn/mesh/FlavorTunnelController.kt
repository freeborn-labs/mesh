package dev.freeborn.mesh

import android.content.Context
import android.content.Intent
import android.net.LocalSocket
import android.net.LocalSocketAddress
import android.net.VpnService
import android.os.Build
import dev.freeborn.mesh.vpn.MeshVpnService
import java.io.File

/**
 * Opt-in `root` flavor tunnel controller.
 *
 * Probes the local `freeborn-meshd` Unix domain socket provisioned by the
 * Magisk / KernelSU / APatch module first. If the daemon socket is absent
 * or unreachable, falls back cleanly to standard `VpnService`.
 */
class FlavorTunnelController : TunnelController {

    private fun isRootDaemonAvailable(): Boolean {
        val socketFile = File(ROOT_DAEMON_SOCKET)
        if (!socketFile.exists()) return false
        return try {
            LocalSocket().use { socket ->
                socket.connect(
                    LocalSocketAddress(
                        ROOT_DAEMON_SOCKET,
                        LocalSocketAddress.Namespace.FILESYSTEM,
                    ),
                )
                socket.isConnected
            }
        } catch (_: Exception) {
            false
        }
    }

    override fun backendLabel(): String =
        if (isRootDaemonAvailable()) "Root Daemon Socket (/dev/tun)" else "Android VpnService (fallback)"

    override fun prepareVpnIntent(context: Context): Intent? =
        if (isRootDaemonAvailable()) null else VpnService.prepare(context)

    override fun startTunnel(context: Context) {
        if (isRootDaemonAvailable()) {
            // Daemon is already managing /dev/tun; trigger IPC tunnel start when wired.
            WeaveEngineBridge.startTunnel(tunFd = -1)
            return
        }
        val intent = Intent(context, MeshVpnService::class.java).apply {
            action = MeshVpnService.ACTION_START
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            context.startForegroundService(intent)
        } else {
            context.startService(intent)
        }
    }

    override fun stopTunnel(context: Context) {
        if (isRootDaemonAvailable()) {
            WeaveEngineBridge.stopTunnel()
            return
        }
        val intent = Intent(context, MeshVpnService::class.java).apply {
            action = MeshVpnService.ACTION_STOP
        }
        context.startService(intent)
    }

    companion object {
        const val ROOT_DAEMON_SOCKET = "/data/adb/freeborn-mesh/meshd.sock"
    }
}
