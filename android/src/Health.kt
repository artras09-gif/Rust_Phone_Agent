package io.phonehub.usb

import android.app.ActivityManager
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.BatteryManager
import android.os.Build
import android.os.SystemClock
import org.json.JSONObject

object Health {
    fun read(context:Context):String{
        val battery=context.registerReceiver(null,IntentFilter(Intent.ACTION_BATTERY_CHANGED))
        val value=battery?.getIntExtra(BatteryManager.EXTRA_LEVEL,-1) ?: -1
        val scale=battery?.getIntExtra(BatteryManager.EXTRA_SCALE,-1) ?: -1
        val temperature=battery?.getIntExtra(BatteryManager.EXTRA_TEMPERATURE,Int.MIN_VALUE) ?: Int.MIN_VALUE
        val supply=battery?.getIntExtra(BatteryManager.EXTRA_PLUGGED,-1) ?: -1
        val current=battery?.getIntExtra(BatteryManager.EXTRA_STATUS,-1) ?: -1
        val percent=if(value>=0 && scale>0) (value*100/scale).coerceIn(0,100) else JSONObject.NULL
        val lastExit = runCatching {
            context.getSystemService(ActivityManager::class.java)
                .getHistoricalProcessExitReasons(context.packageName, 0, 1)
                .firstOrNull()
        }.getOrNull()
        return JSONObject()
            .put("model",Build.MODEL)
            .put("android",Build.VERSION.RELEASE)
            .put("sdk",Build.VERSION.SDK_INT)
            .put("uptime_seconds",SystemClock.elapsedRealtime()/1000)
            .put("control_state", Control.state(context).wire)
            .put("transport_recovery", TransportAuthorization(context).state().name.lowercase())
            .put("keep_alive", KeepAlive.snapshot(context))
            .put("usb_state", UsbState.read(context))
            .put("usb_silent_sessions", AccessorySession.silentSessions)
            .put("usb_silent_session_at_ms", AccessorySession.lastSilentAtMs ?: JSONObject.NULL)
            .put("android_last_exit_reason", lastExit?.reason ?: JSONObject.NULL)
            .put("android_last_exit_at_ms", lastExit?.timestamp ?: JSONObject.NULL)
            .put("charge_pct",percent)
            .put("temperature_c",if(temperature!=Int.MIN_VALUE) temperature/10.0 else JSONObject.NULL)
            .put("power_source",when(supply){
                BatteryManager.BATTERY_PLUGGED_AC->"ac"
                BatteryManager.BATTERY_PLUGGED_USB->"usb"
                BatteryManager.BATTERY_PLUGGED_WIRELESS->"wireless"
                0->"battery"
                else->"unknown"
            })
            .put("charging", when(current){
                BatteryManager.BATTERY_STATUS_CHARGING,BatteryManager.BATTERY_STATUS_FULL->true
                BatteryManager.BATTERY_STATUS_DISCHARGING,BatteryManager.BATTERY_STATUS_NOT_CHARGING->false
                else->JSONObject.NULL
            }).toString()
    }
}
