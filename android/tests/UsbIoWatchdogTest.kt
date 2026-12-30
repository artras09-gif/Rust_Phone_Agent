package io.phonehub.usb

fun main() {
    val watchdog = UsbIoWatchdog()
    check(!watchdog.timedOut(600_000L)) { "Ожидание первой команды не должно закрывать USB" }

    watchdog.beginWrite(600_000L)
    check(!watchdog.timedOut(624_999L))
    check(watchdog.timedOut(625_000L)) { "Зависшая передача должна прерываться" }
    watchdog.endWrite()
    check(!watchdog.timedOut(1_200_000L)) { "После передачи USB может ждать ПК без таймаута" }

    watchdog.beginWrite(1_200_000L)
    watchdog.endWrite()
    check(!watchdog.timedOut(1_800_000L))
}
