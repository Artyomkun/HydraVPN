package frontend.vpn.tun

import android.net.VpnService
import android.os.ParcelFileDescriptor
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.Closeable
import java.io.FileInputStream
import java.io.FileOutputStream
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.net.InetSocketAddress
import java.net.Socket
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.security.SecureRandom
import javax.crypto.Cipher
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec

class TunRelay(
    private val pfd: ParcelFileDescriptor,
    private val apiHost: String,
    private val apiPort: Int,
    private val vpnService: VpnService,
    private val authToken: ByteArray = DEFAULT_AUTH_TOKEN,
    tunnelKey: ByteArray = DEFAULT_TUNNEL_KEY
) {
    @Volatile
    private var running = false

    @Volatile
    private var tunInput: FileInputStream? = null

    @Volatile
    private var tunOutput: FileOutputStream? = null

    @Volatile
    private var socket: Socket? = null

    @Volatile
    private var socketInput: InputStream? = null

    @Volatile
    private var socketOutput: OutputStream? = null

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private var readJob: Job? = null
    private var writeJob: Job? = null

    private val keySpec = SecretKeySpec(tunnelKey, "AES")
    private val encryptCipher = Cipher.getInstance(CIPHER_TRANSFORMATION)
    private val decryptCipher = Cipher.getInstance(CIPHER_TRANSFORMATION)
    private val random = SecureRandom()
    private val reconnectLock = Any()

    suspend fun start() = withContext(Dispatchers.IO) {
        if (running) return@withContext
        running = true

        tunInput = FileInputStream(pfd.fileDescriptor)
        tunOutput = FileOutputStream(pfd.fileDescriptor)

        if (!reconnect()) {
            running = false
            closeQuietly()
            return@withContext
        }

        readJob = scope.launch { readLoop() }
        writeJob = scope.launch { writeLoop() }
    }

    suspend fun stop() = withContext(Dispatchers.IO) {
        running = false
        closeQuietly()
        readJob?.cancelAndJoin()
        writeJob?.cancelAndJoin()
        readJob = null
        writeJob = null
    }

    private fun openSocket(): Boolean {
        closeSocketStreams()
        var newSocket: Socket? = null
        return try {
            newSocket = Socket()
            vpnService.protect(newSocket)
            newSocket.connect(InetSocketAddress(apiHost, apiPort), CONNECT_TIMEOUT_MS)
            newSocket.soTimeout = READ_TIMEOUT_MS
            socket = newSocket
            socketInput = newSocket.getInputStream()
            socketOutput = newSocket.getOutputStream()
            true
        } catch (_: Exception) {
            newSocket.closeQuietly()
            closeSocketStreams()
            false
        }
    }

    private fun authenticate(): Boolean {
        val out = socketOutput ?: return false
        val input = socketInput ?: return false
        return try {
            out.write(encryptPacket(authToken))
            out.flush()
            readAndDecryptPacket(input).contentEquals(AUTH_OK)
        } catch (_: Exception) {
            false
        }
    }

    private fun reconnect(failedSocket: Socket? = null): Boolean {
        synchronized(reconnectLock) {
            if (failedSocket != null && socket !== failedSocket && socketOutput != null && socketInput != null) {
                return true
            }
            if (failedSocket == null && socketOutput != null && socketInput != null) {
                return true
            }
            closeSocketStreams()
            return openSocket() && authenticate()
        }
    }

    private suspend fun readLoop() {
        val buffer = ByteArray(TUN_BUFFER_SIZE)
        while (running && currentCoroutineContext().isActive) {
            var currentSocket: Socket? = null
            try {
                val input = tunInput ?: break
                val len = input.read(buffer)
                if (len <= 0) continue

                currentSocket = socket
                val out = socketOutput ?: if (reconnect()) socketOutput else null
                if (out == null) {
                    delay(RECONNECT_BACKOFF_MS)
                    continue
                }
                currentSocket = socket

                val frame = encryptPacket(buffer.copyOfRange(0, len))
                out.write(frame)
                out.flush()
            } catch (_: Exception) {
                if (running) {
                    reconnect(currentSocket)
                    delay(RECONNECT_BACKOFF_MS)
                }
            }
        }
    }

    private suspend fun writeLoop() {
        while (running && currentCoroutineContext().isActive) {
            var currentSocket: Socket? = null
            try {
                currentSocket = socket
                val input = socketInput ?: if (reconnect()) socketInput else null
                if (input == null) {
                    delay(RECONNECT_BACKOFF_MS)
                    continue
                }
                currentSocket = socket

                val plaintext = readAndDecryptPacket(input)
                val output = tunOutput ?: break
                output.write(plaintext)
                output.flush()
            } catch (_: Exception) {
                if (running) {
                    reconnect(currentSocket)
                    delay(RECONNECT_BACKOFF_MS)
                }
            }
        }
    }

    private fun encryptPacket(plaintext: ByteArray): ByteArray {
        val nonce = ByteArray(NONCE_SIZE)
        random.nextBytes(nonce)
        val ciphertext = synchronized(encryptCipher) {
            encryptCipher.init(Cipher.ENCRYPT_MODE, keySpec, GCMParameterSpec(TAG_SIZE_BITS, nonce))
            encryptCipher.doFinal(plaintext)
        }
        return ByteBuffer.allocate(4 + NONCE_SIZE + ciphertext.size).order(ByteOrder.BIG_ENDIAN).putInt(ciphertext.size).put(nonce).put(ciphertext).array()
    }

    private fun readAndDecryptPacket(input: InputStream): ByteArray {
        val lenBuf = ByteArray(4)
        readFully(input, lenBuf)
        val ctLen = ByteBuffer.wrap(lenBuf).order(ByteOrder.BIG_ENDIAN).int
        if (ctLen < MIN_CIPHERTEXT_LEN || ctLen > MAX_CIPHERTEXT_LEN) {
            throw IOException("Invalid frame length: $ctLen")
        }

        val nonce = ByteArray(NONCE_SIZE)
        readFully(input, nonce)
        val ciphertext = ByteArray(ctLen)
        readFully(input, ciphertext)

        return synchronized(decryptCipher) {
            decryptCipher.init(Cipher.DECRYPT_MODE, keySpec, GCMParameterSpec(TAG_SIZE_BITS, nonce))
            decryptCipher.doFinal(ciphertext)
        }
    }

    private fun readFully(input: InputStream, buffer: ByteArray) {
        var offset = 0
        while (offset < buffer.size) {
            val read = input.read(buffer, offset, buffer.size - offset)
            if (read <= 0) throw IOException("Connection closed")
            offset += read
        }
    }

    private fun closeQuietly() {
        closeSocketStreams()
        tunInput.closeQuietly()
        tunOutput.closeQuietly()
        pfd.closeQuietly()
        tunInput = null
        tunOutput = null
    }

    private fun closeSocketStreams() {
        socketInput.closeQuietly()
        socketOutput.closeQuietly()
        socket.closeQuietly()
        socket = null
        socketInput = null
        socketOutput = null
    }

    private fun Closeable?.closeQuietly() {
        try {
            this?.close()
        } catch (_: Exception) {
        }
    }

    private companion object {
        const val CIPHER_TRANSFORMATION = "AES/GCM/NoPadding"
        const val NONCE_SIZE = 12
        const val TAG_SIZE_BITS = 128
        const val MIN_CIPHERTEXT_LEN = 16
        const val MAX_CIPHERTEXT_LEN = 65535
        const val TUN_BUFFER_SIZE = 32767
        const val CONNECT_TIMEOUT_MS = 5000
        const val READ_TIMEOUT_MS = 30000
        const val RECONNECT_BACKOFF_MS = 100L

        val AUTH_OK = "OK".toByteArray()
        val DEFAULT_AUTH_TOKEN = "HYDRAVPN_TUNNEL_".toByteArray()
        val DEFAULT_TUNNEL_KEY = "hydravpn_tunnel_key_abcdefghij!!".toByteArray()
    }
}