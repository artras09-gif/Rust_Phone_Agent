package io.phonehub.usb

import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import org.json.JSONObject

// UsbManager keeps the last accessory in its list after the phone leaves accessory mode,
// for example after a USB mode change from the notification shade. The sticky USB state
// broadcast is the only public source that tells whether the accessory function is active.
internal object UsbState {
    // UsbManager.ACTION_USB_STATE and its extras are hidden from the public SDK.
    private const val ACTION = "android.hardware.usb.action.USB_STATE"
    private const val ACCESSORY = "accessory"
    // Android adds one extra per active function and nothing for an inactive one.
    private val FUNCTIONS = listOf(ACCESSORY, "mtp", "ptp", "rndis", "midi", "ncm", "adb", "audio_source")

    private fun state(context: Context): Intent? = runCatching {
        context.registerReceiver(null, IntentFilter(ACTION))
    }.getOrNull()

    // null means the phone does not report its functions and the accessory list must be trusted.
    fun accessoryActive(context: Context): Boolean? {
        val state = state(context) ?: return null
        if (!state.hasExtra("connected") || FUNCTIONS.none { state.hasExtra(it) }) return null
        return state.getBooleanExtra(ACCESSORY, false)
    }

    fun read(context: Context): JSONObject {
        val state = state(context)
        return JSONObject()
            .put("connected", state?.getBooleanExtra("connected", false) ?: JSONObject.NULL)
            .put("configured", state?.getBooleanExtra("configured", false) ?: JSONObject.NULL)
            .put("accessory", accessoryActive(context) ?: JSONObject.NULL)
    }
}