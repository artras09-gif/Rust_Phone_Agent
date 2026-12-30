package io.phonehub.usb

internal class UsbIoWatchdog {
    private var writeStartedAt: Long? = null

    // A read with no request from the PC is normal, even after a long idle period.
    fun beginWrite(now: Long) { writeStartedAt = now }

    fun endWrite() { writeStartedAt = null }

    fun timedOut(now: Long): Boolean = writeStartedAt?.let { now - it >= 25_000L } ?: false
}
