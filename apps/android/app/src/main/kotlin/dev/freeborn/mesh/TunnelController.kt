package dev.freeborn.mesh

import android.content.Context
import android.content.Intent

/**
 * Flavor-provided controller separating store-safe `VpnService` execution
 * from the opt-in `root` flavor's local daemon Unix socket probe.
 */
interface TunnelController {
    fun backendLabel(): String
    fun prepareVpnIntent(context: Context): Intent?
    fun startTunnel(context: Context)
    fun stopTunnel(context: Context)
}
