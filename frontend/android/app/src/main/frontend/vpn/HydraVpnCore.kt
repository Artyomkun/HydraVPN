package frontend.vpn

import android.content.Context
import java.lang.ref.WeakReference
import java.util.concurrent.ConcurrentLinkedQueue
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong

object HydraVpnCore {
    const val STATE_DISCONNECTED = 0
    const val STATE_CONNECTING = 1
    const val STATE_CONNECTED = 2
    const val STATE_ERROR = 4

    private const val MAX_QUEUED_EVENTS = 100

    private val state = AtomicInteger(STATE_DISCONNECTED)
    private val bytesUp = AtomicLong(0L)
    private val bytesDown = AtomicLong(0L)
    private val events = ConcurrentLinkedQueue<Map<String, Any>>()

    @Volatile
    private var config: String? = null

    @Volatile
    private var serviceRef: WeakReference<HydraVpnService>? = null

    @Volatile
    private var contextRef: WeakReference<Context>? = null

    @Volatile
    private var apiHost: String = "192.168.0.208"

    @Volatile
    private var apiPort: Int = 8081

    @JvmStatic
    fun attach(context: Context) {
        contextRef = WeakReference(context)
    }

    @JvmStatic
    fun setApiTarget(host: String, port: Int) {
        require(host.isNotBlank()) { "API host must not be blank" }
        require(port in 1..65535) { "API port must be in 1..65535, got $port" }
        apiHost = host.trim()
        apiPort = port
    }

    @JvmStatic
    fun getApiHost(): String = apiHost

    @JvmStatic
    fun getApiPort(): Int = apiPort

    @JvmStatic
    fun getConfig(): String? = config

    @JvmStatic
    fun nativeInit(configJson: String): Int = connect(configJson)

    @JvmStatic
    fun connect(configJson: String): Int {
        if (configJson.isBlank()) {
            state.set(STATE_ERROR)
            pushEvent("error", mapOf("message" to "Empty config"))
            return -1
        }
        config = configJson
        resetStats()
        state.set(STATE_CONNECTING)
        pushEvent("connecting", mapOf("host" to apiHost, "port" to apiPort))
        return 0
    }

    @JvmStatic
    fun disconnect(): Int {
        state.set(STATE_DISCONNECTED)
        serviceRef?.clear()
        serviceRef = null
        pushEvent("disconnected", emptyMap())
        return 0
    }

    @JvmStatic
    fun state(): Int = state.get()

    @JvmStatic
    fun setState(newState: Int) {
        state.set(newState)
    }

    @JvmStatic
    fun isConnected(): Boolean = state.get() == STATE_CONNECTED

    @JvmStatic
    fun addStats(upBytes: Long, downBytes: Long) {
        if (upBytes > 0) bytesUp.addAndGet(upBytes)
        if (downBytes > 0) bytesDown.addAndGet(downBytes)
    }

    @JvmStatic
    fun resetStats() {
        bytesUp.set(0L)
        bytesDown.set(0L)
    }

    @JvmStatic
    fun stats(): Map<String, Long> = mapOf(
        "up" to bytesUp.get(),
        "down" to bytesDown.get()
    )

    @JvmStatic
    fun pushEvent(type: String, details: Map<String, Any> = emptyMap()) {
        while (events.size >= MAX_QUEUED_EVENTS) {
            events.poll()
        }
        events.offer(
            mapOf(
                "type" to type,
                "timestamp" to System.currentTimeMillis(),
                "details" to details
            )
        )
    }

    @JvmStatic
    fun pollEvents(): List<Map<String, Any>> {
        val drained = ArrayList<Map<String, Any>>()
        while (true) {
            val event = events.poll() ?: break
            drained.add(event)
        }
        return drained
    }

    @JvmStatic
    fun setService(service: HydraVpnService?) {
        serviceRef = service?.let { 
            WeakReference(it) 
        }
    }

    @JvmStatic
    fun getService(): HydraVpnService? = serviceRef?.get()

    @JvmStatic
    fun getContext(): Context? = contextRef?.get()
}