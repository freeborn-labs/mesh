package dev.freeborn.mesh

import android.content.Context
import android.content.Intent
import android.net.VpnService
import android.os.Build
import dev.freeborn.mesh.vpn.MeshVpnService

/**
 * Store-safe (`stock`) tunnel controller.
 *
 * Uses Android `VpnService` exclusively. Contains no root daemon probing,
 * no shell execution, and no privileged binary hooks.
 */
class FlavorTunnelController : TunnelController {
    override fun backendLabel(): String = "Android VpnService"

    override fun prepareVpnIntent(context: Context): Intent? = VpnService.prepare(context)

    override fun startTunnel(context: Context) {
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
        val intent = Intent(context, MeshVpnService::class.java).apply {
            action = MeshVpnService.ACTION_STOP
        }
        context.startService(intent)
    }
}
