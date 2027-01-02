package io.phonehub.usb

fun main() {
    check(!UsbSessionPolicy.isSilent(0L, 0L, 900_000L)) { "Сессия без открытого узла не считается молчащей" }
    check(!UsbSessionPolicy.isSilent(1_000L, 0L, 15_999L)) { "До 15 секунд сессия ждёт ПК" }
    check(UsbSessionPolicy.isSilent(1_000L, 0L, 16_000L)) { "Сессия без пакетов должна освобождать узел" }
    check(!UsbSessionPolicy.isSilent(1_000L, 1_200L, 900_000L)) { "Пакет от ПК отменяет молчание" }
    check(UsbSessionPolicy.retryAt(1_000L) == 61_000L)
}