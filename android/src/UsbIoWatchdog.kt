package io.phonehub.usb

internal class UsbIoWatchdog {
    enum class Operation { READ, WRITE }

    private var operation: Operation? = null
    private var startedAt = 0L
    private var replied = false

    fun begin(operation: Operation, now: Long) {
        this.operation = operation
        startedAt = now
    }

    fun end(successful: Boolean) {
        if (successful && operation == Operation.WRITE) replied = true
        operation = null
    }

    fun timedOut(now: Long): Boolean {
        val limit = when (operation) {
            Operation.READ -> if (replied) 120_000L else 60_000L
            Operation.WRITE -> 25_000L
            null -> return false
        }
        return now - startedAt >= limit
    }
}
