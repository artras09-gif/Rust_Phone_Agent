package io.phonehub.usb

internal enum class RecoveryState {
    ENABLED, PAUSED;

    companion object {
        fun decide(paused: Boolean): RecoveryState = if (paused) PAUSED else ENABLED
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