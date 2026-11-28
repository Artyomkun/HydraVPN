package frontend

import android.content.Intent
import android.content.Context
import android.net.VpnService
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.widget.Toast
import frontend.vpn.HydraVpnCore
import frontend.vpn.HydraVpnService
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodChannel
import io.flutter.plugin.common.MethodCall

class MainActivity : FlutterActivity() {
    companion object {
        private const val CHANNEL_NAME = "hydravpn/platform"
        private const val VPN_REQUEST_CODE = 4711
    }

    private var pendingVpnResult: MethodChannel.Result? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
    }

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        HydraVpnCore.attach(this)
        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, CHANNEL_NAME).setMethodCallHandler { 
            call, result -> when (call.method) {
                "prepareVpn" -> requestVpnPermission(result)
                "connectVpn" -> handleConnectVpn(call, result)
                "disconnectVpn" -> handleDisconnectVpn(result)
                else -> result.notImplemented()
            }
        }
    }

    override fun cleanUpFlutterEngine(flutterEngine: FlutterEngine) {
        super.cleanUpFlutterEngine(flutterEngine)
        HydraVpnCore.disconnect()
    }

    private fun handleConnectVpn(call: MethodCall, result: MethodChannel.Result) {
        if (VpnService.prepare(this) != null) {
            result.error("no_permission", "VPN permission not granted. Call prepareVpn first.", null)
            return
        }

        try {
            val args = call.arguments as? Map<*, *> ?: run {
                result.error("bad_args", "Expected Map arguments", null)
                return
            }
            val apiHost = args["apiHost"] as? String ?: "192.168.0.208"
            val apiPort = args["apiPort"] as? Int ?: 8081

            HydraVpnCore.setApiTarget(apiHost, apiPort)

            val intent = Intent(this, HydraVpnService::class.java).apply {
                action = "CONNECT"
                putExtra("api_host", apiHost)
                putExtra("api_port", apiPort)
                putExtra("mtu", 1400)
                putExtra("dns", "1.1.1.1")
            }
            if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.O) {
                startForegroundService(intent)
            } else {
                startService(intent)
            }
            result.success(0)
        } catch (e: Exception) {
            result.error("connect_failed", e.message, null)
        }
    }

    private fun handleDisconnectVpn(result: MethodChannel.Result) {
        try {
            val intent = Intent(this, HydraVpnService::class.java).apply {
                action = "DISCONNECT"
            }
            if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.O) {
                startForegroundService(intent)
            } else {
                startService(intent)
            }
            HydraVpnCore.disconnect()
            result.success(0)
        } catch (e: Exception) {
            result.error("disconnect_failed", e.message, null)
        }
    }

    private fun requestVpnPermission(result: MethodChannel.Result) {
        val intent: Intent? = VpnService.prepare(this)
        if (intent == null) {
            result.success(true)
            return
        }
        pendingVpnResult = result
        startActivityForResult(intent, VPN_REQUEST_CODE)
    }

    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        if (requestCode == VPN_REQUEST_CODE) {
            pendingVpnResult?.success(resultCode == RESULT_OK)
            pendingVpnResult = null
        } else {
            super.onActivityResult(requestCode, resultCode, data)
        }
    }
}
