package io.phonehub.usb

import android.content.Context
import android.util.Base64
import com.neovisionaries.ws.client.WebSocket
import com.neovisionaries.ws.client.WebSocketAdapter
import com.neovisionaries.ws.client.WebSocketException
import com.neovisionaries.ws.client.WebSocketFactory
import com.neovisionaries.ws.client.WebSocketFrame
import org.json.JSONObject
import java.io.IOException
import java.net.URI
import java.security.KeyStore
import java.security.cert.CertificateFactory
import java.util.concurrent.ArrayBlockingQueue
import java.util.concurrent.Semaphore
import java.util.concurrent.TimeUnit
import java.util.concurrent.ThreadLocalRandom
import javax.net.ssl.SSLContext
import javax.net.ssl.TrustManagerFactory
import kotlin.concurrent.thread

internal class NetworkSession(private val service: TransportService) {
    companion object {
        private fun preferences(context: Context) = context.getSharedPreferences("phonehub_network", Context.MODE_PRIVATE)
        fun hasPairing(context: Context): Boolean = preferences(context).contains("pair")
    }

    private val preferences = preferences(service)
    private var worker: Connection? = null

    @Volatile
    var status: String? = null
        private set

    @Synchronized
    fun begin() {
        if (worker != null) return
        val saved = preferences.getString("pair", null) ?: return
        val connection = Connection(saved)
        worker = connection
        status = "Подключаюсь к ПК по сети"
        connection.start()
    }

    @Synchronized
    fun stop() {
        val old = worker
        worker = null
        status = null
        old?.stop()
    }

    @Synchronized
    fun retrySoon() {
        worker?.retrySoon()
    }

    @Synchronized
    fun configure(data: String) {
        Pairing(data)
        check(preferences.edit().putString("pair", data).commit()) { "Не удалось сохранить привязку" }
        stop()
        begin()
    }

    @Synchronized
    private fun report(connection: Connection, value: String) {
        if (worker === connection) status = value
    }

    private class Pairing(data: String) {
        private val configuration = JSONObject(data)
        val address = URI(configuration.getString("url"))
        val token: String = configuration.getString("token")
        val tls: SSLContext

        init {
            require(address.scheme == "wss" && address.host != null && address.port in 1..65535
                && address.path == "/phonehub" && address.userInfo == null
                && address.query == null && address.fragment == null)
            require(Base64.decode(token, Base64.NO_WRAP).size == 32)
            val der = Base64.decode(configuration.getString("certificate"), Base64.NO_WRAP)
            val certificate = CertificateFactory.getInstance("X.509").generateCertificate(der.inputStream())
            val anchors = KeyStore.getInstance(KeyStore.getDefaultType()).apply {
                load(null, null)
                setCertificateEntry("paired-pc", certificate)
            }
            val trust = TrustManagerFactory.getInstance(TrustManagerFactory.getDefaultAlgorithm()).apply {
                init(anchors)
            }
            tls = SSLContext.getInstance("TLS").apply { init(null, trust.trustManagers, null) }
        }
    }

    private inner class Connection(private val pairingData: String) {
        @Volatile private var running = true
        @Volatile private var active: WebSocket? = null
        private var authenticated = false
        private lateinit var loop: Thread
        private val retry = Semaphore(0)

        fun start() {
            loop = thread(name = "PhoneHub WebSocket", start = false) { reconnect() }
            loop.start()
        }

        fun stop() {
            running = false
            active?.closeTransport()
            loop.interrupt()
        }

        fun retrySoon() {
            if (retry.availablePermits() == 0) retry.release()
        }

        private fun reconnect() {
            val pair = try {
                Pairing(pairingData)
            } catch (_: Exception) {
                report(this, "Сетевая привязка повреждена. Подключите телефон по USB.")
                return
            }
            var delay = 1000L
            while (running) {
                authenticated = false
                try {
                    connected(pair)
                } catch (_: Exception) {
                    // The connection loop also handles TLS failure and server restart.
                }
                if (!running) return
                if (authenticated) delay = 1000L
                report(this, "Сеть недоступна. Повторяю подключение.")
                try {
                    val wait = delay + ThreadLocalRandom.current().nextLong(250, 900)
                    if (retry.tryAcquire(wait, TimeUnit.MILLISECONDS)) {
                        delay = 1000L
                        continue
                    }
                } catch (_: InterruptedException) {
                    return
                }
                delay = (delay * 2).coerceAtMost(15000L)
            }
        }

        private fun connected(pair: Pairing) {
            val channel = WebSocketPackets()
            val socket = WebSocketFactory()
                .setSSLContext(pair.tls)
                .setVerifyHostname(true)
                .setConnectionTimeout(6000)
                .setSocketTimeout(30000)
                .createSocket(pair.address)
                .setFrameQueueSize(16)
                .addListener(channel)
            channel.socket = socket
            active = socket
            try {
                check(running)
                socket.connect()
                val hello = JSONObject().put("identity", service.identity()).put("token", pair.token)
                socket.sendText(hello.toString())
                check(channel.awaitPairing() && running)
                authenticated = true
                report(this, "Сеть на связи")
                Session(service, channel, { !running || channel.closed }).run()
            } finally {
                channel.closed = true
                socket.closeTransport()
                active = null
            }
        }
    }

    private class WebSocketPackets : WebSocketAdapter(), Packets {
        @Volatile var closed = false
        private val auth = ArrayBlockingQueue<Boolean>(1)
        private val packets = ArrayBlockingQueue<ByteArray>(8)
        lateinit var socket: WebSocket

        override fun onTextMessage(websocket: WebSocket, text: String) {
            if (!auth.offer(text == "PhoneHub/1")) closed = true
        }

        override fun onBinaryMessage(websocket: WebSocket, binary: ByteArray) {
            if (binary.size !in 3..16384 || !packets.offer(binary)) {
                closed = true
                websocket.closeTransport()
            }
        }

        override fun onDisconnected(websocket: WebSocket, server: WebSocketFrame?, client: WebSocketFrame?, byServer: Boolean) {
            closed = true
            auth.offer(false)
        }

        override fun onError(websocket: WebSocket, cause: WebSocketException) {
            closed = true
            auth.offer(false)
        }

        fun awaitPairing(): Boolean = auth.poll(6, TimeUnit.SECONDS) == true && !closed

        override fun read(buffer: ByteArray): Int {
            while (!closed) {
                val packet = packets.poll(1, TimeUnit.SECONDS) ?: continue
                packet.copyInto(buffer)
                return packet.size
            }
            return -1
        }

        override fun write(packet: ByteArray) {
            if (closed || !socket.isOpen) throw IOException("Сетевой сеанс закрыт")
            socket.sendBinary(packet)
        }
    }
}

private fun WebSocket.closeTransport() {
    runCatching { connectedSocket.close() }
    disconnect()
}
