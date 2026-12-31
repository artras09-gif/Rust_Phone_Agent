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
import android.os.IBinder
import android.util.Log
import java.util.UUID

class TransportService : Service() {
    companion object {
        private const val CHANNEL = "phonehub_connection"
        private const val NOTIFICATION_ID = 24
        @Volatile internal var active: TransportService? = null
            private set

        internal fun ensureStarted(context: Context) {
            active?.let {
                it.usb.refresh()
                return
            }
            val state = Control.state(context)
            if (state != Control.State.READY && state != Control.State.WAITING && !NetworkSession.hasPairing(context)) return
            try {
                context.startForegroundService(Intent(context, TransportService::class.java))
            } catch (error: RuntimeException) {
                Log.w("PhoneHub", "Android did not start the connection service", error)
            }
        }
    }

    private val usb by lazy { AccessorySession(this) }
    private val network by lazy { NetworkSession(this) }
    private val connectivity by lazy { getSystemService(ConnectivityManager::class.java) }
    internal val commandLock = Any()
    internal val commandJournal by lazy { CommandJournal(applicationContext) }
    private var observingUsb = false
    private var observingNetwork = false
    private val usbEvents = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            when (intent.action) {
                UsbManager.ACTION_USB_ACCESSORY_DETACHED -> usb.accessoryDetached()
                AccessorySession.PERMISSION_CHANGED -> usb.refresh()
            }
        }
    }
    private val networkEvents = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) {
            this@TransportService.network.retrySoon()
        }
    }

    override fun onCreate() {
        super.onCreate()
        val notifications = getSystemService(NotificationManager::class.java)
        notifications.createNotificationChannel(
            NotificationChannel(CHANNEL, "Связь PhoneHub", NotificationManager.IMPORTANCE_LOW)
        )
        val open = PendingIntent.getActivity(this, 0, Intent(this, Main::class.java), PendingIntent.FLAG_IMMUTABLE)
        val notification = Notification.Builder(this, CHANNEL)
            .setSmallIcon(android.R.drawable.stat_notify_sync)
            .setContentTitle("PhoneHub USB")
            .setContentText("Поддерживаю подключение к ПК")
            .setOngoing(true)
            .setContentIntent(open)
            .build()
        try {
            startForeground(NOTIFICATION_ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE)
        } catch (error: RuntimeException) {
            Log.w("PhoneHub", "Android refused foreground connection service", error)
            stopSelf()
            return
        }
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
            connectivity.registerDefaultNetworkCallback(networkEvents)
            observingNetwork = true
        } catch (error: RuntimeException) {
            Log.w("PhoneHub", "Network events unavailable. Continuing reconnection attempts.", error)
        }
        usb.begin()
        network.begin()
        active = this
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int =
        if (active === this) START_STICKY else START_NOT_STICKY

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onDestroy() {
        if (active === this) active = null
        if (observingUsb) unregisterReceiver(usbEvents)
        if (observingNetwork) connectivity.unregisterNetworkCallback(networkEvents)
        usb.stop()
        network.stop()
        super.onDestroy()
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
        if (intent.action == Intent.ACTION_BOOT_COMPLETED || intent.action == Intent.ACTION_MY_PACKAGE_REPLACED) {
            TransportService.ensureStarted(context)
        }
    }
}
