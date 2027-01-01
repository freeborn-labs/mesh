package dev.freeborn.mesh.vpn

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.content.Intent
import android.net.VpnService
import android.os.Build
import android.os.ParcelFileDescriptor
import android.util.Log
import java.io.File
import java.util.concurrent.atomic.AtomicReference

/**
 * Store-safe Android [VpnService] establishing a TUN interface and passing its
 * raw file descriptor plus a [VpnService.protect] callback into `weave-ffi`.
 */
class WeaveVpnService : VpnService() {
    companion object {
        const val ACTION_START = "dev.freeborn.mesh.vpn.action.START"
        const val ACTION_STOP = "dev.freeborn.mesh.vpn.action.STOP"

        const val EXTRA_MTU = "mtu"
        const val EXTRA_RELAY_ENDPOINT = "relayEndpoint"
        const val EXTRA_STORAGE_MODE = "storageMode"
        const val EXTRA_STATE_DIR = "stateDir"

        private const val TAG = "WeaveVpnService"
        private const val CHANNEL_ID = "weave_vpn_channel"
        private const val NOTIFICATION_ID = 44339

        // Virtual interface defaults (RFC 1918 / ULA placeholder for mesh routing).
        private const val TUN_ADDRESS_V4 = "10.77.0.2"
        private const val TUN_PREFIX_V4 = 32
        private const val TUN_ADDRESS_V6 = "fd77:4642::2"
        private const val TUN_PREFIX_V6 = 128

        val currentState = AtomicReference(VpnSnapshot.disconnected())
    }

    private var tunInterface: ParcelFileDescriptor? = null
    private var engine: WeaveEngineBridge? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_STOP -> {
                stopTunnel()
                stopSelf()
                return START_NOT_STICKY
            }
            ACTION_START -> {
                startForeground(NOTIFICATION_ID, buildNotification())
                val mtu = intent.getIntExtra(EXTRA_MTU, WeaveFfiLoader.DEFAULT_TUN_MTU)
                val relayEndpoint = intent.getStringExtra(EXTRA_RELAY_ENDPOINT)
                val storageMode = intent.getStringExtra(EXTRA_STORAGE_MODE) ?: "encrypted"
                val stateDir = intent.getStringExtra(EXTRA_STATE_DIR)
                    ?: File(filesDir, "weave-state").absolutePath
                startTunnel(mtu, relayEndpoint, storageMode, stateDir)
                return START_STICKY
            }
            else -> return START_NOT_STICKY
        }
    }

    override fun onRevoke() {
        stopTunnel()
        super.onRevoke()
    }

    override fun onDestroy() {
        stopTunnel()
        super.onDestroy()
    }

    private fun startTunnel(
        mtu: Int,
        relayEndpoint: String?,
        storageMode: String,
        stateDir: String,
    ) {
        currentState.set(
            VpnSnapshot(
                status = "connecting",
                backend = "androidVpnService",
                tunActive = false,
                relayEnabled = false,
                estimatedMemoryBytes = 0L,
                memoryCeilingBytes = WeaveFfiLoader.IOS_NE_MEMORY_CEILING_BYTES,
                lastError = null,
            ),
        )

        try {
            stopTunnelInternal()

            val boundedMtu = mtu.coerceIn(576, 9000)
            val builder = Builder()
                .setSession("Freeborn Mesh")
                .setMtu(boundedMtu)
                .addAddress(TUN_ADDRESS_V4, TUN_PREFIX_V4)
                .addAddress(TUN_ADDRESS_V6, TUN_PREFIX_V6)
                .setBlocking(false)

            val pfd = builder.establish()
                ?: throw IllegalStateException("VpnService.Builder.establish() returned null")
            tunInterface = pfd

            // Keep raw fd lifetime owned by ParcelFileDescriptor until detached.
            val tunFd = pfd.fd

            val protector = object : WeaveSocketProtector {
                override fun protectRawFd(fd: Int) {
                    if (!protect(fd)) {
                        throw IllegalStateException("VpnService.protect($fd) rejected socket fd")
                    }
                }
            }

            // Protect the TUN fd before attaching it to the engine bridge.
            protector.protectRawFd(tunFd)

            val stateDirectory = File(stateDir)
            if (!stateDirectory.exists()) {
                stateDirectory.mkdirs()
            }

            val factory = WeaveFfiLoader.factory
            val activeEngine = factory?.invoke(stateDirectory.absolutePath, storageMode, protector)
            engine = activeEngine

            var relayEnabled = false
            var estimatedBytes = 0L
            var ceilingBytes = WeaveFfiLoader.IOS_NE_MEMORY_CEILING_BYTES

            if (activeEngine != null) {
                activeEngine.configureRelay(relayEndpoint?.takeIf { it.isNotBlank() })
                if (!relayEndpoint.isNullOrBlank()) {
                    activeEngine.setRelayMode(true)
                }
                val status = activeEngine.startTunnel(tunFd)
                relayEnabled = status.relayEnabled
                estimatedBytes = status.estimatedMemoryBytes
                ceilingBytes = status.memoryCeilingBytes
            } else {
                Log.i(TAG, "weave-ffi UniFFI factory not attached; TUN fd $tunFd is ready.")
            }

            currentState.set(
                VpnSnapshot(
                    status = "connected",
                    backend = "androidVpnService",
                    tunActive = true,
                    relayEnabled = relayEnabled,
                    estimatedMemoryBytes = estimatedBytes,
                    memoryCeilingBytes = ceilingBytes,
                    lastError = null,
                ),
            )
        } catch (err: Exception) {
            Log.e(TAG, "Failed to start Android VpnService tunnel", err)
            stopTunnelInternal()
            currentState.set(
                VpnSnapshot(
                    status = "error",
                    backend = "androidVpnService",
                    tunActive = false,
                    relayEnabled = false,
                    estimatedMemoryBytes = 0L,
                    memoryCeilingBytes = WeaveFfiLoader.IOS_NE_MEMORY_CEILING_BYTES,
                    lastError = err.message ?: "unknown tunnel error",
                ),
            )
        }
    }

    private fun stopTunnel() {
        stopTunnelInternal()
        currentState.set(VpnSnapshot.disconnected())
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
            stopForeground(STOP_FOREGROUND_REMOVE)
        } else {
            @Suppress("DEPRECATION")
            stopForeground(true)
        }
    }

    private fun stopTunnelInternal() {
        try {
            engine?.stopTunnel()
        } catch (err: Exception) {
            Log.w(TAG, "Error stopping weave-ffi tunnel", err)
        } finally {
            engine = null
        }
        try {
            tunInterface?.close()
        } catch (err: Exception) {
            Log.w(TAG, "Error closing TUN ParcelFileDescriptor", err)
        } finally {
            tunInterface = null
        }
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
                .setContentText("Mesh tunnel active")
                .setSmallIcon(android.R.drawable.stat_sys_warning)
                .setOngoing(true)
                .build()
        }
        @Suppress("DEPRECATION")
        return Notification.Builder(this)
            .setContentTitle("Freeborn Mesh")
            .setContentText("Mesh tunnel active")
            .setSmallIcon(android.R.drawable.stat_sys_warning)
            .setOngoing(true)
            .build()
    }
}

data class VpnSnapshot(
    val status: String,
    val backend: String,
    val tunActive: Boolean,
    val relayEnabled: Boolean,
    val estimatedMemoryBytes: Long,
    val memoryCeilingBytes: Long,
    val lastError: String?,
) {
    companion object {
        fun disconnected(): VpnSnapshot = VpnSnapshot(
            status = "disconnected",
            backend = "androidVpnService",
            tunActive = false,
            relayEnabled = false,
            estimatedMemoryBytes = 0L,
            memoryCeilingBytes = WeaveFfiLoader.IOS_NE_MEMORY_CEILING_BYTES,
            lastError = null,
        )
    }
}
