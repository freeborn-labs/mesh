package dev.freeborn.mesh.vpn

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.content.Intent
import android.net.VpnService
import android.os.Build
import android.os.ParcelFileDescriptor
import dev.freeborn.mesh.SocketProtector
import dev.freeborn.mesh.StorageMode
import dev.freeborn.mesh.WeaveEngineBridge

/**
 * Ordinary (non-rooted) Android TUN backend using `android.net.VpnService`.
 *
 * Passes both the established TUN file descriptor and a `VpnService.protect(fd)`
 * callback into `weave-ffi` (`SocketProtector`) so outbound mesh packets bypass
 * the VPN tunnel without routing loops.
 */
class MeshVpnService : VpnService() {

    private var tunInterface: ParcelFileDescriptor? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_STOP -> {
                stopMeshTunnel()
                stopSelf()
                return START_NOT_STICKY
            }
            else -> {
                startForeground(NOTIFICATION_ID, buildNotification())
                startMeshTunnel()
                return START_STICKY
            }
        }
    }

    private fun startMeshTunnel() {
        if (tunInterface != null) return

        val builder = Builder()
            .setSession("Freeborn Mesh")
            .setMtu(1400)
            .addAddress("10.250.0.2", 24)
            .addRoute("10.250.0.0", 24)

        val established = builder.establish() ?: return
        tunInterface = established

        val protector = SocketProtector { fd -> protect(fd) }
        WeaveEngineBridge.init(
            stateDir = filesDir.absolutePath,
            storageMode = StorageMode.ENCRYPTED,
            socketProtector = protector,
        )
        WeaveEngineBridge.startTunnel(established.fd)
    }

    private fun stopMeshTunnel() {
        WeaveEngineBridge.stopTunnel()
        tunInterface?.close()
        tunInterface = null
    }

    override fun onRevoke() {
        stopMeshTunnel()
        super.onRevoke()
    }

    override fun onDestroy() {
        stopMeshTunnel()
        super.onDestroy()
    }

    private fun buildNotification(): Notification {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val manager = getSystemService(NotificationManager::class.java)
            val channel = NotificationChannel(
                CHANNEL_ID,
                "Freeborn Mesh Tunnel",
                NotificationManager.IMPORTANCE_LOW,
            )
            manager.createNotificationChannel(channel)
            return Notification.Builder(this, CHANNEL_ID)
                .setContentTitle("Freeborn Mesh")
                .setContentText("Encrypted mesh tunnel active")
                .setSmallIcon(android.R.drawable.stat_sys_warning)
                .setOngoing(true)
                .build()
        }
        @Suppress("DEPRECATION")
        return Notification.Builder(this)
            .setContentTitle("Freeborn Mesh")
            .setContentText("Encrypted mesh tunnel active")
            .setSmallIcon(android.R.drawable.stat_sys_warning)
            .setOngoing(true)
            .build()
    }

    companion object {
        const val ACTION_START = "dev.freeborn.mesh.action.START"
        const val ACTION_STOP = "dev.freeborn.mesh.action.STOP"
        private const val CHANNEL_ID = "freeborn_mesh_vpn"
        private const val NOTIFICATION_ID = 1001
    }
}
