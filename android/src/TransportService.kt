package io.phonehub.usb

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.ServiceInfo
import android.hardware.usb.UsbManager
import android.net.ConnectivityManager
import android.net.Network
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.SystemClock
import android.util.Log
import java.util.UUID

class TransportService : Service() {
    companion object {
        private const val CHANNEL = "phonehub_connection"
        private const val NOTIFICATION_ID = 24
        private const val SUPERVISION_INTERVAL_MS = KeepAlivePolicy.SUPERVISION_INTERVAL_MS
        internal const val ACTION_PAUSE = "io.phonehub.usb.PAUSE_TRANSPORT"
        private var lastStartRequest: Long? = null
        @Volatile internal var active: TransportService? = null
            private set
        internal var startupMessage: String? = null
            private set

        internal fun ensureStarted(context: Context) {
            if (KeepAlive.paused(context)) {
                KeepAlive.disarm(context)
                return
            }
            active?.let {
                it.revive()
                KeepAlive.armIfNeeded(context, KeepAlivePolicy.WATCHDOG_INTERVAL_MS)
                return
            }
            val now = SystemClock.elapsedRealtime()
            if (lastStartRequest?.let { now - it < SUPERVISION_INTERVAL_MS } == true) return
            lastStartRequest = now
            try {
                context.startForegroundService(Intent(context, TransportService::class.java))
            } catch (error: RuntimeException) {
                startupMessage = "Android отложил запуск службы связи."
                Log.w("PhoneHub", "Android did not start the connection service", error)
                KeepAlive.startFailed(context, "Android отложил запуск службы связи.")
            }
        }

        internal fun pause(context: Context) {
            TransportAuthorization(context).pause()
            KeepAlive.disarm(context)
            active?.closeConnections()
            context.stopService(Intent(context, TransportService::class.java))
            context.stopService(Intent(context, ProjectionCapture::class.java))
            lastStartRequest = null
        }
    }

    private val usb by lazy { AccessorySession(this) }
    private val network by lazy { NetworkSession(this) }
    private val connectivity by lazy { getSystemService(ConnectivityManager::class.java) }
    private val authorization by lazy { TransportAuthorization(this) }
    private val handler = Handler(Looper.getMainLooper())
    private val supervision = Runnable { supervise() }
    internal val commandLock = Any()
    internal val commandJournal by lazy { CommandJournal(applicationContext) }
    @Volatile internal var accepting = false
        private set
    @Volatile private var lastSupervision = 0L
    private var acceptingSince = 0L
    private var lastKeepAlive = 0L
    private var foreground = false
    private var startupFailed = false
    private var observingUsb = false
    private var observingNetwork = false
    private var defaultNetwork: Network? = null
    private val usbEvents = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            if (!accepting) return
            when (intent.action) {
                UsbManager.ACTION_USB_ACCESSORY_DETACHED -> usb.accessoryDetached()
                AccessorySession.PERMISSION_CHANGED -> usb.refresh()
            }
        }
    }
    private val networkEvents = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) {
            handler.post {
                if (accepting && defaultNetwork != network) {
                    defaultNetwork = network
                    this@TransportService.network.routeChanged()
                }
            }
        }

        override fun onLost(network: Network) {
            handler.post {
                if (accepting && defaultNetwork == network) {
                    defaultNetwork = null
                    this@TransportService.network.routeChanged()
                }
            }
        }
    }

    override fun onCreate() {
        super.onCreate()
        KeepAlive.installCrashGuard(applicationContext)
        val notifications = getSystemService(NotificationManager::class.java)
        notifications.createNotificationChannel(
            NotificationChannel(CHANNEL, "Связь PhoneHub", NotificationManager.IMPORTANCE_LOW)
        )
        val open = PendingIntent.getActivity(this, 0, Intent(this, Main::class.java), PendingIntent.FLAG_IMMUTABLE)
        val pause = PendingIntent.getBroadcast(
            this, 0, Intent(this, TransportStartup::class.java).setAction(ACTION_PAUSE), PendingIntent.FLAG_IMMUTABLE
        )
        val notification = Notification.Builder(this, CHANNEL)
            .setSmallIcon(android.R.drawable.stat_notify_sync)
            .setContentTitle("PhoneHub USB")
            .setContentText("Поддерживаю подключение к ПК")
            .setOngoing(true)
            .setContentIntent(open)
            .addAction(Notification.Action.Builder(null, "Остановить связь", pause).build())
            .build()
        try {
            startForeground(NOTIFICATION_ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE)
            foreground = true
        } catch (error: RuntimeException) {
            startupMessage = "Android не разрешил запустить службу связи."
            Log.w("PhoneHub", "Android refused foreground connection service", error)
            KeepAlive.startFailed(applicationContext, "Android не разрешил запустить службу связи.")
            startupFailed = true
            stopSelf()
            return
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (!foreground) {
            stopSelf(startId)
            return START_NOT_STICKY
        }
        if (authorization.state() == RecoveryState.PAUSED) {
            stopForPause()
            return START_NOT_STICKY
        }
        if (!accepting) startConnections()
        return START_STICKY
    }

    private fun startConnections() {
        startupMessage = null
        accepting = true
        active = this
        val now = SystemClock.elapsedRealtime()
        lastSupervision = now
        acceptingSince = now
        lastKeepAlive = now
        KeepAlive.startSucceeded(applicationContext)
        KeepAlive.holdLocks(applicationContext)
        val filter = IntentFilter(UsbManager.ACTION_USB_ACCESSORY_DETACHED).apply {
            addAction(AccessorySession.PERMISSION_CHANGED)
        }
        try {
            if (Build.VERSION.SDK_INT >= 33) registerReceiver(usbEvents, filter, RECEIVER_NOT_EXPORTED)
            else registerReceiver(usbEvents, filter)
            observingUsb = true
        } catch (error: RuntimeException) {
            Log.w("PhoneHub", "USB events unavailable. Using periodic USB checks.", error)
        }
        try {
            defaultNetwork = connectivity.activeNetwork
            connectivity.registerDefaultNetworkCallback(networkEvents)
            observingNetwork = true
        } catch (error: RuntimeException) {
            Log.w("PhoneHub", "Network events unavailable. Continuing reconnection attempts.", error)
        }
        try {
            usb.begin()
        } catch (error: RuntimeException) {
            Log.w("PhoneHub", "USB start failed. Retrying with periodic checks.", error)
        }
        try {
            network.begin()
        } catch (error: RuntimeException) {
            Log.w("PhoneHub", "Network start failed. Retrying with periodic checks.", error)
        }
        handler.postDelayed(supervision, SUPERVISION_INTERVAL_MS)
    }

    private fun supervise() {
        if (!accepting) return
        val now = SystemClock.elapsedRealtime()
        lastSupervision = now
        try {
            if (authorization.state() == RecoveryState.PAUSED) {
                stopForPause()
                return
            }
            try {
                usb.begin()
            } catch (error: RuntimeException) {
                Log.w("PhoneHub", "USB supervision failed", error)
            }
            network.supervise(now)
            if (now - lastKeepAlive >= KeepAlivePolicy.KEEP_ALIVE_TICK_MS) {
                lastKeepAlive = now
                KeepAlive.tick(applicationContext, now, acceptingSince)
            }
        } catch (error: RuntimeException) {
            Log.w("PhoneHub", "Connection supervision failed", error)
        }
        handler.postDelayed(supervision, SUPERVISION_INTERVAL_MS)
    }

    internal fun supervisionFresh(): Boolean =
        accepting && SystemClock.elapsedRealtime() - lastSupervision < KeepAlivePolicy.SUPERVISION_STALE_MS

    internal fun revive() {
        if (accepting && supervisionFresh()) {
            usb.refresh()
            return
        }
        closeConnections()
        if (foreground && authorization.state() != RecoveryState.PAUSED) startConnections()
    }

    private fun stopForPause() {
        closeConnections()
        stopService(Intent(this, ProjectionCapture::class.java))
        stopSelf()
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onTaskRemoved(rootIntent: Intent?) {
        super.onTaskRemoved(rootIntent)
        if (authorization.state() != RecoveryState.PAUSED) {
            // The process is usually killed right after the swipe: restart in seconds, not minutes.
            KeepAlive.arm(applicationContext, KeepAlivePolicy.RETRY_DELAY_MS)
        }
    }

    override fun onDestroy() {
        closeConnections()
        if (!startupFailed && authorization.state() != RecoveryState.PAUSED) {
            KeepAlive.arm(applicationContext, KeepAlivePolicy.RETRY_DELAY_MS)
        }
        super.onDestroy()
    }

    private fun closeConnections() {
        if (!accepting) return
        accepting = false
        handler.removeCallbacks(supervision)
        if (active === this) active = null
        KeepAlive.releaseLocks()
        usb.stop()
        network.stop()
        if (observingUsb) runCatching { unregisterReceiver(usbEvents) }
        if (observingNetwork) runCatching { connectivity.unregisterNetworkCallback(networkEvents) }
        observingUsb = false
        observingNetwork = false
        defaultNetwork = null
    }

    internal fun connectionStatus(): String = listOfNotNull(usb.status, network.status).joinToString("\n")

    internal fun requestUsbFromForeground(): Boolean = usb.requestFromForeground()

    internal fun accessoryAttached() = usb.accessoryAttached()

    internal fun configureNetwork(data: String) = network.configure(data)

    @Synchronized internal fun identity(): String {
        val preferences = getSharedPreferences("usb_identity", MODE_PRIVATE)
        val existing = preferences.getString("id", null)
        if (existing != null) return existing
        val generated = UUID.randomUUID().toString()
        check(preferences.edit().putString("id", generated).commit())
        return generated
    }
}

class TransportStartup : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        when (intent.action) {
            TransportService.ACTION_PAUSE -> TransportService.pause(context)
            KeepAlive.ACTION_WATCHDOG -> KeepAlive.onWatchdog(context)
            Intent.ACTION_BOOT_COMPLETED, Intent.ACTION_MY_PACKAGE_REPLACED -> {
                KeepAlive.arm(context)
                TransportService.ensureStarted(context)
            }
        }
    }
}