package io.phonehub.usb

import android.app.AlarmManager
import android.app.AppOpsManager
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.net.wifi.WifiManager
import android.os.BatteryManager
import android.os.Build
import android.os.PowerManager
import android.os.Process
import android.os.SystemClock
import android.util.Log
import org.json.JSONObject
import kotlin.system.exitProcess

internal object KeepAlive {
    const val ACTION_WATCHDOG = "io.phonehub.usb.WATCHDOG_TRANSPORT"
    private const val CHANNEL_ATTENTION = "phonehub_attention"
    private const val ATTENTION_ID = 25
    private const val USB_NOTICE_ID = 26
    private const val WATCHDOG_REQUEST = 41
    private const val PREFERENCES = "phonehub_keep_alive"
    private const val KEY_FAILURES = "start_failures"
    private const val KEY_RESTARTS = "watchdog_restarts"
    private const val KEY_CRASH_STREAK = "crash_streak"
    private const val KEY_LAST_CRASH = "last_crash"
    private const val KEY_LAST_CRASH_AT = "last_crash_at_ms"
    private const val MIUI_OP_AUTO_START = 10008
    private const val UPDATE_FLAGS = PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE

    @Volatile private var armed = false
    @Volatile private var crashGuardInstalled = false
    @Volatile private var wakeLock: PowerManager.WakeLock? = null
    @Volatile private var wifiLock: WifiManager.WifiLock? = null

    private fun preferences(context: Context) =
        context.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE)

    private fun watchdogPending(context: Context): PendingIntent = PendingIntent.getBroadcast(
        context,
        WATCHDOG_REQUEST,
        Intent(context, TransportStartup::class.java).setAction(ACTION_WATCHDOG),
        UPDATE_FLAGS,
    )

    fun arm(context: Context, delayMs: Long = KeepAlivePolicy.WATCHDOG_INTERVAL_MS): Boolean {
        val alarms = context.getSystemService(AlarmManager::class.java)
        val at = SystemClock.elapsedRealtime() + delayMs.coerceAtLeast(1_000L)
        val pending = watchdogPending(context)
        return try {
            if (canScheduleExactAlarms(context)) {
                alarms.setExactAndAllowWhileIdle(AlarmManager.ELAPSED_REALTIME_WAKEUP, at, pending)
            } else {
                alarms.setAndAllowWhileIdle(AlarmManager.ELAPSED_REALTIME_WAKEUP, at, pending)
            }
            armed = true
            true
        } catch (error: RuntimeException) {
            Log.w("PhoneHub", "Could not arm the connection watchdog", error)
            armed = false
            false
        }
    }

    fun armIfNeeded(context: Context, delayMs: Long) {
        if (!armed) arm(context, delayMs)
    }

    fun disarm(context: Context) {
        try {
            context.getSystemService(AlarmManager::class.java).cancel(watchdogPending(context))
        } catch (error: RuntimeException) {
            Log.w("PhoneHub", "Could not cancel the connection watchdog", error)
        }
        armed = false
    }

    fun onWatchdog(context: Context) {
        armed = false
        val service = TransportService.active
        when (KeepAlivePolicy.decide(paused(context), service?.accepting == true, service?.supervisionFresh() == true)) {
            KeepAlivePolicy.Action.DISARM -> {
                disarm(context)
                return
            }
            KeepAlivePolicy.Action.RESTART -> {
                count(context, KEY_RESTARTS)
                TransportService.ensureStarted(context)
                armIfNeeded(context, KeepAlivePolicy.RETRY_DELAY_MS)
                return
            }
            KeepAlivePolicy.Action.KEEP -> arm(context)
        }
    }

    fun startSucceeded(context: Context) {
        preferences(context).edit().putInt(KEY_FAILURES, 0).apply()
        cancelAttention(context)
        arm(context)
    }

    fun startFailed(context: Context, message: String) {
        val failures = count(context, KEY_FAILURES)
        attention(context, "Связь PhoneHub прервана", "$message Откройте приложение, чтобы восстановить связь.")
        arm(context, KeepAlivePolicy.retryDelay(failures - 1))
    }

    fun tick(context: Context, now: Long, acceptingSince: Long) {
        armIfNeeded(context, KeepAlivePolicy.WATCHDOG_INTERVAL_MS)
        if (now - acceptingSince >= KeepAlivePolicy.KEEP_ALIVE_TICK_MS) {
            val prefs = preferences(context)
            if (prefs.getInt(KEY_CRASH_STREAK, 0) != 0) prefs.edit().putInt(KEY_CRASH_STREAK, 0).apply()
        }
        updateWifiLock(context)
    }

    fun installCrashGuard(context: Context) {
        if (crashGuardInstalled) return
        crashGuardInstalled = true
        val app = context.applicationContext
        val previous = Thread.getDefaultUncaughtExceptionHandler()
        Thread.setDefaultUncaughtExceptionHandler { thread, error ->
            // Recovery is scheduled before diagnostics: a failing report must not lose the restart.
            runCatching { armAfterCrash(app) }
            runCatching { recordCrash(app, error) }
            if (previous != null) {
                previous.uncaughtException(thread, error)
            } else {
                Process.killProcess(Process.myPid())
                exitProcess(10)
            }
        }
    }

private fun armAfterCrash(context: Context) {
        if (paused(context)) return
        val streak = preferences(context).getInt(KEY_CRASH_STREAK, 0) + 1
        arm(context, KeepAlivePolicy.retryDelay(streak - 1))
    }    private fun recordCrash(context: Context, error: Throwable): Int {
        val description = "${error.javaClass.name}: ${error.message ?: ""}".take(300)
        val prefs = preferences(context)
        val streak = prefs.getInt(KEY_CRASH_STREAK, 0) + 1
        prefs.edit()
            .putInt(KEY_CRASH_STREAK, streak)
            .putString(KEY_LAST_CRASH, description)
            .putLong(KEY_LAST_CRASH_AT, System.currentTimeMillis())
            .commit()
        Log.e("PhoneHub", "PhoneHub crashed: $description", error)
        attention(context, "Связь PhoneHub прервана", "Сбой: $description")
        return streak
    }

    fun holdLocks(context: Context) {
        val lock = wakeLock ?: createWakeLock(context)
        if (lock != null && !lock.isHeld) {
            try {
                lock.acquire()
            } catch (error: RuntimeException) {
                Log.w("PhoneHub", "Could not hold the CPU wake lock", error)
            }
        }
        updateWifiLock(context)
    }

    fun releaseLocks() {
        try {
            wakeLock?.release()
        } catch (error: RuntimeException) {
            Log.w("PhoneHub", "Could not release the CPU wake lock", error)
        }
        wakeLock = null
        releaseWifiLock()
    }

    private fun createWakeLock(context: Context): PowerManager.WakeLock? = try {
        val created = context.getSystemService(PowerManager::class.java)
            .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "PhoneHub:connection")
        created.setReferenceCounted(false)
        wakeLock = created
        created
    } catch (error: RuntimeException) {
        Log.w("PhoneHub", "Could not create the CPU wake lock", error)
        null
    }

    private fun updateWifiLock(context: Context) {
        if (!charging(context)) {
            releaseWifiLock()
            return
        }
        val lock = wifiLock ?: createWifiLock(context) ?: return
        if (!lock.isHeld) {
            try {
                lock.acquire()
            } catch (error: RuntimeException) {
                Log.w("PhoneHub", "Could not hold the Wi-Fi lock", error)
            }
        }
    }

    private fun createWifiLock(context: Context): WifiManager.WifiLock? = try {
        @Suppress("DEPRECATION")
        val created = context.getSystemService(WifiManager::class.java)
            .createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "PhoneHub:connection")
        created.setReferenceCounted(false)
        wifiLock = created
        created
    } catch (error: RuntimeException) {
        Log.w("PhoneHub", "Could not create the Wi-Fi lock", error)
        null
    }

    private fun releaseWifiLock() {
        try {
            wifiLock?.release()
        } catch (error: RuntimeException) {
            Log.w("PhoneHub", "Could not release the Wi-Fi lock", error)
        }
        wifiLock = null
    }

    private fun charging(context: Context): Boolean {
        val battery = context.registerReceiver(null, IntentFilter(Intent.ACTION_BATTERY_CHANGED)) ?: return false
        val plugged = battery.getIntExtra(BatteryManager.EXTRA_PLUGGED, 0)
        val status = battery.getIntExtra(BatteryManager.EXTRA_STATUS, -1)
        return plugged != 0 ||
            status == BatteryManager.BATTERY_STATUS_CHARGING ||
            status == BatteryManager.BATTERY_STATUS_FULL
    }

    private fun count(context: Context, key: String): Int {
        val prefs = preferences(context)
        val next = prefs.getInt(key, 0) + 1
        prefs.edit().putInt(key, next).apply()
        return next
    }

    private fun attention(context: Context, title: String, text: String) =
        post(context, ATTENTION_ID, title, text)

    /** The accessory is attached but Android holds no grant: only a visible activity can ask again. */
    fun usbAccessNeeded(context: Context, needed: Boolean) {
        if (needed) {
            post(
                context,
                USB_NOTICE_ID,
                "PhoneHub: подтвердите доступ к USB",
                "Откройте приложение и разрешите доступ к USB-аксессуару, чтобы ПК вернул связь.",
            )
            return
        }
        try {
            context.getSystemService(NotificationManager::class.java).cancel(USB_NOTICE_ID)
        } catch (error: RuntimeException) {
            Log.w("PhoneHub", "Could not cancel the USB access notification", error)
        }
    }

    private fun post(context: Context, id: Int, title: String, text: String) {
        try {
            val manager = context.getSystemService(NotificationManager::class.java)
            manager.createNotificationChannel(
                NotificationChannel(CHANNEL_ATTENTION, "Связь PhoneHub: внимание", NotificationManager.IMPORTANCE_HIGH)
            )
            val open = PendingIntent.getActivity(
                context,
                0,
                Intent(context, Main::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP),
                PendingIntent.FLAG_IMMUTABLE,
            )
            val notification = Notification.Builder(context, CHANNEL_ATTENTION)
                .setSmallIcon(android.R.drawable.stat_notify_error)
                .setContentTitle(title)
                .setContentText(text)
                .setStyle(Notification.BigTextStyle().bigText(text))
                .setContentIntent(open)
                .setAutoCancel(true)
                .setOnlyAlertOnce(true)
                .build()
            manager.notify(id, notification)
        } catch (error: RuntimeException) {
            Log.w("PhoneHub", "Could not post the attention notification", error)
        }
    }

    private fun cancelAttention(context: Context) {
        try {
            context.getSystemService(NotificationManager::class.java).cancel(ATTENTION_ID)
        } catch (error: RuntimeException) {
            Log.w("PhoneHub", "Could not cancel the attention notification", error)
        }
    }

    fun canScheduleExactAlarms(context: Context): Boolean =
        Build.VERSION.SDK_INT < 31 || context.getSystemService(AlarmManager::class.java).canScheduleExactAlarms()

    fun ignoringBatteryOptimizations(context: Context): Boolean =
        context.getSystemService(PowerManager::class.java).isIgnoringBatteryOptimizations(context.packageName)

    fun paused(context: Context): Boolean = TransportAuthorization(context).state() == RecoveryState.PAUSED

    fun isXiaomi(): Boolean =
        Build.MANUFACTURER.equals("Xiaomi", ignoreCase = true) ||
            Build.BRAND.equals("Redmi", ignoreCase = true) ||
            Build.BRAND.equals("POCO", ignoreCase = true)

    fun autostartAllowed(context: Context): Boolean? {
        if (!isXiaomi()) return null
        return try {
            val ops = context.getSystemService(AppOpsManager::class.java)
            val method = AppOpsManager::class.java.getMethod(
                "checkOpNoThrow", Int::class.javaPrimitiveType, Int::class.javaPrimitiveType, String::class.java
            )
            method.invoke(ops, MIUI_OP_AUTO_START, Process.myUid(), context.packageName) == AppOpsManager.MODE_ALLOWED
        } catch (error: Exception) {
            null
        }
    }

    fun snapshot(context: Context): JSONObject {
        val prefs = preferences(context)
        return JSONObject()
            .put("watchdog_armed", armed)
            .put("watchdog_exact", canScheduleExactAlarms(context))
            .put("wake_lock", wakeLock?.isHeld == true)
            .put("wifi_lock", wifiLock?.isHeld == true)
            .put("battery_optimization_ignored", ignoringBatteryOptimizations(context))
            .put("autostart_allowed", autostartAllowed(context) ?: JSONObject.NULL)
            .put("start_failures", prefs.getInt(KEY_FAILURES, 0))
            .put("watchdog_restarts", prefs.getInt(KEY_RESTARTS, 0))
            .put("last_crash", prefs.getString(KEY_LAST_CRASH, null) ?: JSONObject.NULL)
            .put(
                "last_crash_at_ms",
                if (prefs.contains(KEY_LAST_CRASH_AT)) prefs.getLong(KEY_LAST_CRASH_AT, 0L) else JSONObject.NULL
            )
    }
}