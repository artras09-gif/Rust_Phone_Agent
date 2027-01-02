package io.phonehub.usb

fun main() {
    check(RecoveryState.decide(false) == RecoveryState.ENABLED)
    check(RecoveryState.decide(true) == RecoveryState.PAUSED)

    val heartbeat = NetworkHeartbeat()
    check(!heartbeat.isStale(60_000L)) { "The connection has its own deadline while awaiting authentication" }
    heartbeat.received(60_000L)
    check(!heartbeat.isStale(104_999L))
    check(heartbeat.isStale(105_000L))
    heartbeat.received(105_000L)
    check(!heartbeat.isStale(105_001L)) { "New traffic resets the silence deadline" }
}