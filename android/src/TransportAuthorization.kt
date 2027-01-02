package io.phonehub.usb

import android.content.Context
import android.util.Log

internal class TransportAuthorization(private val context: Context) {
    companion object {
        private const val PAUSED = "paused"
    }

    private val preferences = context.getSharedPreferences("phonehub_recovery", Context.MODE_PRIVATE)

    fun state(): RecoveryState = RecoveryState.decide(preferences.getBoolean(PAUSED, false))

    fun pause() {
        if (!preferences.edit().putBoolean(PAUSED, true).commit()) {
            Log.e("PhoneHub", "Could not persist the requested connection pause")
        }
    }

    fun resume(): Boolean = preferences.edit().putBoolean(PAUSED, false).commit()
}