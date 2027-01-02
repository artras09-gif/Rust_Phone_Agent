package io.phonehub.usb

fun main() {
    check(KeepAlivePolicy.decide(true, true, true) == KeepAlivePolicy.Action.DISARM)
    check(KeepAlivePolicy.decide(true, false, false) == KeepAlivePolicy.Action.DISARM)
    check(KeepAlivePolicy.decide(false, false, false) == KeepAlivePolicy.Action.RESTART)
    check(KeepAlivePolicy.decide(false, false, true) == KeepAlivePolicy.Action.RESTART)
    check(KeepAlivePolicy.decide(false, true, false) == KeepAlivePolicy.Action.RESTART)
    check(KeepAlivePolicy.decide(false, true, true) == KeepAlivePolicy.Action.KEEP)

    check(KeepAlivePolicy.retryDelay(0) == 2_000L)
    check(KeepAlivePolicy.retryDelay(1) == 4_000L)
    check(KeepAlivePolicy.retryDelay(2) == 8_000L)
    check(KeepAlivePolicy.retryDelay(7) == 256_000L)
    check(KeepAlivePolicy.retryDelay(8) == KeepAlivePolicy.RETRY_MAX_DELAY_MS)
    check(KeepAlivePolicy.retryDelay(100) == KeepAlivePolicy.RETRY_MAX_DELAY_MS)
    check(KeepAlivePolicy.retryDelay(-1) == 2_000L)

    check(KeepAlivePolicy.SUPERVISION_STALE_MS > KeepAlivePolicy.SUPERVISION_INTERVAL_MS)
    check(KeepAlivePolicy.RETRY_MAX_DELAY_MS == KeepAlivePolicy.WATCHDOG_INTERVAL_MS)
    check(KeepAlivePolicy.RETRY_DELAY_MS >= 1_000L) { "Android does not deliver alarms faster than one second" }
}