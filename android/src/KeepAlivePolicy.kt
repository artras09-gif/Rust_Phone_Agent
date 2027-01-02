package io.phonehub.usb

internal object KeepAlivePolicy {
    const val WATCHDOG_INTERVAL_MS = 300_000L
    const val RETRY_DELAY_MS = 2_000L
    const val RETRY_MAX_DELAY_MS = 300_000L
    const val SUPERVISION_INTERVAL_MS = 5_000L
    const val SUPERVISION_STALE_MS = 30_000L
    const val KEEP_ALIVE_TICK_MS = 60_000L

    internal enum class Action { DISARM, KEEP, RESTART }

    fun decide(paused: Boolean, accepting: Boolean, supervisionFresh: Boolean): Action = when {
        paused -> Action.DISARM
        !accepting || !supervisionFresh -> Action.RESTART
        else -> Action.KEEP
    }

    fun retryDelay(failures: Int): Long {
        val shift = failures.coerceIn(0, 8)
        return (RETRY_DELAY_MS shl shift).coerceAtMost(RETRY_MAX_DELAY_MS)
    }
}