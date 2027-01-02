package io.phonehub.usb

internal object UsbSessionPolicy {
    // A session that never received a packet cannot be told apart from a stale accessory
    // left in UsbManager after the phone left accessory mode. It must not hold the node.
    const val SILENT_TIMEOUT_MS = 15_000L
    const val SILENT_RETRY_MS = 60_000L

    fun isSilent(openedAt: Long, lastPacketAt: Long, now: Long): Boolean =
        openedAt > 0L && lastPacketAt == 0L && now - openedAt >= SILENT_TIMEOUT_MS

    fun retryAt(now: Long): Long = now + SILENT_RETRY_MS
}