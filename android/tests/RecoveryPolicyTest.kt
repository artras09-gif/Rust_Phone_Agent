package io.phonehub.usb

fun main() {
    val oldStop = "1234:6000"
    val newStop = "1234:8000"
    check(RecoveryState.decide(true, false, null, null) == RecoveryState.ENABLED)
    check(RecoveryState.decide(true, false, oldStop, null) == RecoveryState.STOPPED_BY_ANDROID)
    check(RecoveryState.decide(true, false, oldStop, oldStop) == RecoveryState.ENABLED)
    check(RecoveryState.decide(true, false, newStop, oldStop) == RecoveryState.STOPPED_BY_ANDROID)
    check(RecoveryState.decide(true, true, oldStop, oldStop) == RecoveryState.PAUSED)
    check(RecoveryState.decide(false, false, oldStop, oldStop) == RecoveryState.PERMISSION_REQUIRED)

    val heartbeat = NetworkHeartbeat()
    check(!heartbeat.isStale(60_000L)) { "The connection has its own deadline while awaiting authentication" }
    heartbeat.received(60_000L)
    check(!heartbeat.isStale(104_999L))
    check(heartbeat.isStale(105_000L))
    heartbeat.received(105_000L)
    check(!heartbeat.isStale(105_001L)) { "New traffic resets the silence deadline" }
}
