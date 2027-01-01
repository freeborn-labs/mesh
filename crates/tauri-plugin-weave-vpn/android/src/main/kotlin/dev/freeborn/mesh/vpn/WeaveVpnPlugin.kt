package dev.freeborn.mesh.vpn

import android.app.Activity
import android.content.Intent
import android.net.VpnService
import androidx.activity.result.ActivityResult
import androidx.core.content.ContextCompat
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin

@InvokeArg
class StartVpnArgs {
    var relayEndpoint: String? = null
    var mtu: Int? = null
    var storageMode: String? = null
    var stateDir: String? = null
}

/**
 * Tauri v2 Android plugin exposing Freeborn Mesh VPN controls.
 *
 * The `main` / `stock` source set intentionally contains zero elevated-privilege
 * hooks or daemon socket probes. Optional elevated daemon probing lives exclusively
 * in the `src/root/` flavor source set.
 */
@TauriPlugin
class WeaveVpnPlugin(private val activity: Activity) : Plugin(activity) {
    private var pendingArgs: StartVpnArgs? = null

    @Command
    fun startVpn(invoke: Invoke) {
        val args = invoke.parseArgs(StartVpnArgs::class.java)
        val prepareIntent = VpnService.prepare(activity)
        if (prepareIntent != null) {
            pendingArgs = args
            startActivityForResult(invoke, prepareIntent, "onVpnPermissionResult")
            return
        }
        dispatchStart(args)
        invoke.resolve(snapshotToJson(WeaveVpnService.currentState.get()))
    }

    @ActivityCallback
    private fun onVpnPermissionResult(invoke: Invoke, result: ActivityResult) {
        val args = pendingArgs ?: StartVpnArgs()
        pendingArgs = null
        if (result.resultCode != Activity.RESULT_OK) {
            invoke.reject("VPN permission was denied by the user")
            return
        }
        dispatchStart(args)
        invoke.resolve(snapshotToJson(WeaveVpnService.currentState.get()))
    }

    @Command
    fun stopVpn(invoke: Invoke) {
        val intent = Intent(activity, WeaveVpnService::class.java).apply {
            action = WeaveVpnService.ACTION_STOP
        }
        activity.startService(intent)
        invoke.resolve(snapshotToJson(VpnSnapshot.disconnected()))
    }

    @Command
    fun getVpnState(invoke: Invoke) {
        invoke.resolve(snapshotToJson(WeaveVpnService.currentState.get()))
    }

    @Command
    fun isRootDaemonAvailable(invoke: Invoke) {
        invoke.resolveObject(JSObject().put("value", DaemonProbe.isAvailable()))
    }

    private fun dispatchStart(args: StartVpnArgs) {
        val intent = Intent(activity, WeaveVpnService::class.java).apply {
            action = WeaveVpnService.ACTION_START
            putExtra(WeaveVpnService.EXTRA_MTU, args.mtu ?: WeaveFfiLoader.DEFAULT_TUN_MTU)
            args.relayEndpoint?.let { putExtra(WeaveVpnService.EXTRA_RELAY_ENDPOINT, it) }
            args.storageMode?.let { putExtra(WeaveVpnService.EXTRA_STORAGE_MODE, it) }
            args.stateDir?.let { putExtra(WeaveVpnService.EXTRA_STATE_DIR, it) }
        }
        ContextCompat.startForegroundService(activity, intent)
    }

    private fun snapshotToJson(snapshot: VpnSnapshot): JSObject {
        val obj = JSObject()
        obj.put("status", snapshot.status)
        obj.put("backend", snapshot.backend)
        obj.put("tunActive", snapshot.tunActive)
        obj.put("relayEnabled", snapshot.relayEnabled)
        obj.put("estimatedMemoryBytes", snapshot.estimatedMemoryBytes)
        obj.put("memoryCeilingBytes", snapshot.memoryCeilingBytes)
        snapshot.lastError?.let { obj.put("lastError", it) }
        return obj
    }
}
