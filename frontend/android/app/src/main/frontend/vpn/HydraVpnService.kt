package frontend.vpn

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.VpnService
import android.os.Build
import android.os.ParcelFileDescriptor
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import frontend.MainActivity
import frontend.vpn.tun.TunRelay
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.security.SecureRandom

class HydraVpnService : VpnService() {
    companion object {
        const val ACTION_CONNECT = "CONNECT"
        const val ACTION_DISCONNECT = "DISCONNECT"

        const val EXTRA_API_HOST = "api_host"
        const val EXTRA_API_PORT = "api_port"
        const val EXTRA_MTU = "mtu"
        const val EXTRA_DNS = "dns"

        private const val TAG = "HydraVpnService"
        private const val CHANNEL_ID = "hydravpn_service"
        private const val NOTIFICATION_ID = 1
        private const val DEFAULT_MTU = 1400
        private const val MIN_MTU = 1280
        private const val MAX_MTU = 1500
        private const val DEFAULT_DNS = "1.1.1.1"
    }

    private val serviceScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private var connectionJob: Job? = null

    @Volatile
    private var tunInterface: ParcelFileDescriptor? = null

    @Volatile
    private var relay: TunRelay? = null

    private var notificationManager: NotificationManager? = null

    override fun onCreate() {
        super.onCreate()
        notificationManager = getSystemService(NOTIFICATION_SERVICE) as? NotificationManager
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent == null) {
            stopSelf()
            return START_NOT_STICKY
        }

        when (intent.action) {
            ACTION_CONNECT -> handleConnect(intent)
            ACTION_DISCONNECT -> handleDisconnect()
        }

        return START_NOT_STICKY
    }

    private fun handleConnect(intent: Intent) {
        startForegroundCompat("Connecting...")

        val apiHost = intent.getStringExtra(EXTRA_API_HOST)?.takeIf { it.isNotBlank() } ?: HydraVpnCore.getApiHost()
        val apiPort = intent.getIntExtra(EXTRA_API_PORT, HydraVpnCore.getApiPort()).takeIf { it in 1..65535 } ?: HydraVpnCore.getApiPort()
        val mtu = intent.getIntExtra(EXTRA_MTU, DEFAULT_MTU).coerceIn(MIN_MTU, MAX_MTU)
        val dns = intent.getStringExtra(EXTRA_DNS)?.takeIf { it.isNotBlank() } ?: DEFAULT_DNS

        val prevJob = connectionJob
        connectionJob = serviceScope.launch {
            prevJob?.cancelAndJoin()
            try {
                cleanupConnection()
                HydraVpnCore.setState(HydraVpnCore.STATE_CONNECTING)

                val pfd = Builder().setSession("HydraVPN").addAddress("10.0.0.2", 32).addAddress("fd00::2", 128).addDnsServer(dns).setMtu(mtu).addRoute("0.0.0.0", 0).addRoute("::", 0).establish()

                if (pfd == null) {
                    HydraVpnCore.setState(HydraVpnCore.STATE_ERROR)
                    HydraVpnCore.pushEvent("error", mapOf("message" to "Failed to establish TUN interface"))
                    stopForegroundCompat()
                    stopSelf()
                    return@launch
                }

                tunInterface = pfd
                val tunnelKey = ByteArray(32).also { SecureRandom().nextBytes(it) }
                val newRelay = TunRelay(
                    pfd = pfd,
                    apiHost = apiHost,
                    apiPort = apiPort,
                    vpnService = this@HydraVpnService,
                    tunnelKey = tunnelKey
                )
                relay = newRelay
                newRelay.start()

                HydraVpnCore.setService(this@HydraVpnService)
                HydraVpnCore.setState(HydraVpnCore.STATE_CONNECTED)
                HydraVpnCore.pushEvent("connected", mapOf("host" to apiHost, "port" to apiPort))
                notificationManager?.notify(NOTIFICATION_ID, buildNotification("Connected"))
            } catch (e: CancellationException) {
                withContext(NonCancellable) {
                    cleanupConnection()
                }
                throw e
            } catch (e: Exception) {
                Log.w(TAG, "Failed to establish VPN connection", e)
                cleanupConnection()
                HydraVpnCore.setState(HydraVpnCore.STATE_ERROR)
                HydraVpnCore.pushEvent("error", mapOf("message" to (e.message ?: "Connection failed")))
                stopForegroundCompat()
                stopSelf()
            }
        }
    }

    private fun handleDisconnect() {
        val prevJob = connectionJob
        connectionJob = serviceScope.launch {
            prevJob?.cancelAndJoin()
            cleanupConnection()
            HydraVpnCore.setService(null)
            HydraVpnCore.setState(HydraVpnCore.STATE_DISCONNECTED)
            HydraVpnCore.pushEvent("disconnected", emptyMap())
            stopForegroundCompat()
            stopSelf()
        }
    }

    private suspend fun cleanupConnection() {
        relay?.stop()
        relay = null
        closeTunInterface()
    }

    private fun closeTunInterface() {
        try {
            tunInterface?.close()
        } catch (e: Exception) {
            Log.w(TAG, "Failed to close TUN interface", e)
        } finally {
            tunInterface = null
        }
    }

    override fun onRevoke() {
        handleDisconnect()
        super.onRevoke()
    }

    private fun startForegroundCompat(statusText: String) {
        val notification = buildNotification(statusText)
        val serviceType = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE
        } else {
            0
        }
        ServiceCompat.startForeground(this, NOTIFICATION_ID, notification, serviceType)
    }

    private fun stopForegroundCompat() {
        ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
    }

    private fun buildNotification(statusText: String): Notification {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val channel = NotificationChannel(
                CHANNEL_ID,
                "HydraVPN",
                NotificationManager.IMPORTANCE_LOW
            )
            notificationManager?.createNotificationChannel(channel)
        }

        val intent = Intent(this, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP
        }

        val pendingIntentFlags = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        } else {
            PendingIntent.FLAG_UPDATE_CURRENT
        }

        val pendingIntent = PendingIntent.getActivity(
            this,
            0,
            intent,
            pendingIntentFlags
        )

        return NotificationCompat.Builder(this, CHANNEL_ID)
            .setContentTitle("HydraVPN")
            .setContentText(statusText)
            .setSmallIcon(android.R.drawable.ic_lock_lock)
            .setContentIntent(pendingIntent)
            .setOngoing(true)
            .build()
    }

    override fun onDestroy() {
        connectionJob?.cancel()
        serviceScope.cancel()
        serviceScope.launch {
            relay?.stop()
        }
        relay = null
        closeTunInterface()
        HydraVpnCore.setService(null)
        HydraVpnCore.setState(HydraVpnCore.STATE_DISCONNECTED)
        stopForegroundCompat()
        super.onDestroy()
    }
}