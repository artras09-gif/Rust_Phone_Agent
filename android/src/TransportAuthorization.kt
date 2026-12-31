package io.phonehub.usb

import android.app.ActivityManager
import android.app.ApplicationExitInfo
import android.content.Context
import android.util.Log

internal class TransportAuthorization(private val context: Context) {
    companion object {
        private const val PAUSED = "paused"
        private const val OBSERVED_STOP = "observed_stop"
        private const val ACKNOWLEDGED_STOP = "acknowledged_stop"

        private var systemStopRead = false
        private var systemStop: String? = null

        @Synchronized
        private fun lastSystemStop(context: Context): String? {
            if (!systemStopRead) {
                systemStop = try {
                    context.getSystemService(ActivityManager::class.java)
                        .getHistoricalProcessExitReasons(context.packageName, 0, 16)
                        .firstOrNull {
                            it.processName == context.packageName &&
                                (it.reason == ApplicationExitInfo.REASON_USER_REQUESTED ||
                                    it.reason == ApplicationExitInfo.REASON_USER_STOPPED)
                        }?.let { "${it.pid}:${it.timestamp}" }
                } catch (error: RuntimeException) {
                    Log.w("PhoneHub", "Android process exit history unavailable", error)
                    null
                }
                systemStopRead = true
            }
            return systemStop
        }
    }

    private val preferences = context.getSharedPreferences("phonehub_recovery", Context.MODE_PRIVATE)

    fun state(): RecoveryState = RecoveryState.decide(
        configured = Control.configured(context) == true,
        paused = preferences.getBoolean(PAUSED, false),
        lastUserStop = rememberStop(),
        acknowledgedStop = preferences.getString(ACKNOWLEDGED_STOP, null),
    )

    private fun rememberStop(): String? {
        val saved = preferences.getString(OBSERVED_STOP, null)
        val current = lastSystemStop(context) ?: return saved
        if (saved != current && !preferences.edit().putString(OBSERVED_STOP, current).commit()) {
            Log.e("PhoneHub", "Could not persist the last Android stop")
        }
        return current
    }

    fun pause() {
        if (!preferences.edit().putBoolean(PAUSED, true).commit()) {
            Log.e("PhoneHub", "Could not persist the requested connection pause")
        }
    }

    fun resume(): Boolean = preferences.edit()
        .putBoolean(PAUSED, false)
        .putString(ACKNOWLEDGED_STOP, rememberStop())
        .commit()
}
