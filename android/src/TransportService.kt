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
import android.database.ContentObserver
import android.hardware.usb.UsbManager
import android.net.ConnectivityManager
import android.net.Network
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.SystemClock
import android.provider.Settings
import android.util.Log
import java.util.UUID

class TransportService : Service() {
    companion object {
        private const val CHANNEL = "phonehub_connection"
        private const val NOTIFICATION_ID = 24
        private const val SUPERVISION_INTERVAL_MS = 5_000L
        internal const val ACTION_PAUSE = "io.phonehub.usb.PAUSE_TRANSPORT"
        private var lastStartRequest: Long? = null
        @Volatile internal var active: TransportService? = null
            private set
        internal var startupMessage: String? = null
            private set

        internal fun ensureStarted(context: Context) {
            if (TransportAuthorization(context).state() != RecoveryState.ENABLED) return
            active?.let {
                it.usb.refresh()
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
            }
        }

        internal fun pause(context: Context) {
            TransportAuthorization(context).pause()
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
    private var foreground = false
    private var observingUsb = false
    private var observingNetwork = false
    private var observingAccessibility = false
    private var defaultNetwork: Network? = null
    private val accessibilityEvents = object : ContentObserver(handler) {
        override fun onChange(selfChange: Boolean) {
            if (accepting && authorization.state() != RecoveryState.ENABLED) stopForRevocation()
        }
    }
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
            stopSelf()
            return
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (!foreground || authorization.state() != RecoveryState.ENABLED) {
            if (accepting) stopForRevocation()
            stopSelf(startId)
            return START_NOT_STICKY
        }
        if (!accepting) startConnections()
        return START_STICKY
    }

    private fun startConnections() {
        startupMessage = null
        accepting = true
        active = this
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
            contentResolver.registerContentObserver(
                Settings.Secure.getUriFor(Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES), false, accessibilityEvents
            )
            observingAccessibility = true
            contentResolver.registerContentObserver(
                Settings.Secure.getUriFor(Settings.Secure.ACCESSIBILITY_ENABLED), false, accessibilityEvents
            )
        } catch (error: RuntimeException) {
            Log.w("PhoneHub", "Accessibility observer unavailable. Checking configuration periodically.", error)
        }
        usb.begin()
        network.begin()
        handler.postDelayed(supervision, SUPERVISION_INTERVAL_MS)
    }

    private fun supervise() {
        if (!accepting) return
        if (authorization.state() != RecoveryState.ENABLED) {
            stopForRevocation()
            return
        }
        network.supervise(SystemClock.elapsedRealtime())
        handler.postDelayed(supervision, SUPERVISION_INTERVAL_MS)
    }

    private fun stopForRevocation() {
        closeConnections()
        stopService(Intent(this, ProjectionCapture::class.java))
        stopSelf()
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onDestroy() {
        closeConnections()
        super.onDestroy()
    }

    private fun closeConnections() {
        if (!accepting) return
        accepting = false
        handler.removeCallbacks(supervision)
        if (active === this) active = null
        usb.stop()
        network.stop()
        if (observingUsb) unregisterReceiver(usbEvents)
        if (observingNetwork) connectivity.unregisterNetworkCallback(networkEvents)
        if (observingAccessibility) contentResolver.unregisterContentObserver(accessibilityEvents)
        observingUsb = false
        observingNetwork = false
        observingAccessibility = false
        defaultNetwork = null
    }

    internal fun connectionStatus(): String = listOfNotNull(usb.status, network.status).joinToString("\n")

    internal fun requestUsbFromForeground(): Boolean = usb.requestFromForeground()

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
            Intent.ACTION_BOOT_COMPLETED, Intent.ACTION_MY_PACKAGE_REPLACED -> TransportService.ensureStarted(context)
        }
    }
}
