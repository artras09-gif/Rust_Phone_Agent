package io.phonehub.usb

internal enum class RecoveryState {
    ENABLED, PERMISSION_REQUIRED, PAUSED, STOPPED_BY_ANDROID;

    companion object {
        fun decide(
            configured: Boolean,
            paused: Boolean,
            lastUserStop: String?,
            acknowledgedStop: String?,
        ): RecoveryState = when {
            !configured -> PERMISSION_REQUIRED
            paused -> PAUSED
            lastUserStop != null && lastUserStop != acknowledgedStop -> STOPPED_BY_ANDROID
            else -> ENABLED
        }
    }
}

internal class NetworkHeartbeat {
    companion object {
        private const val TIMEOUT_MS = 45_000L
    }

    @Volatile
    private var lastInbound: Long? = null

    fun received(now: Long) {
        lastInbound = now
    }

    fun isStale(now: Long): Boolean =
        lastInbound?.let { now - it >= TIMEOUT_MS } ?: false
}
