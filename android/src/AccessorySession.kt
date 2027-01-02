package io.phonehub.usb

import android.app.PendingIntent
import android.content.Intent
import android.hardware.usb.UsbAccessory
import android.hardware.usb.UsbManager
import android.os.Handler
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.os.SystemClock
import android.util.Log
import kotlin.concurrent.thread

internal class AccessorySession(private val service: TransportService) {
    companion object {
        const val PERMISSION_CHANGED = "io.phonehub.usb.USB_PERMISSION_CHANGED"
        @Volatile var silentSessions = 0
            private set
        @Volatile var lastSilentAtMs: Long? = null
            private set
    }

    private val usb: UsbManager get() = service.getSystemService(UsbManager::class.java)
    private val handler = Handler(Looper.getMainLooper())
    private var running = false
    private var attached: UsbAccessory? = null
    private var prompted: UsbAccessory? = null
    private var current: Channel? = null
    private var retryAt = 0L
    private var failures = 0
    private var accessoryInactive = false
    private var monitorError: Class<out Exception>? = null
    private var usbNoticeFor: UsbAccessory? = null
    var status = "Ожидаю подключение ПК по USB"
        private set

    private class Channel {
        @Volatile var lastTraffic = 0L
        @Volatile var cancelled = false
            private set
        private var descriptor: ParcelFileDescriptor? = null
        private var openedAt = 0L
        private val watchdog = UsbIoWatchdog()

        @Synchronized fun attach(fd: ParcelFileDescriptor, now: Long): Boolean {
            if (cancelled) {
                fd.close()
                return false
            }
            descriptor = fd
            openedAt = now
            return true
        }

        @Synchronized fun close() {
            cancelled = true
            runCatching { descriptor?.close() }
            descriptor = null
        }

        @Synchronized fun beginWrite() {
            check(!cancelled)
            watchdog.beginWrite(SystemClock.elapsedRealtime())
        }

        @Synchronized fun endWrite() {
            watchdog.endWrite()
        }

        @Synchronized fun closeIfStalled(now: Long): Boolean {
            if (cancelled || !watchdog.timedOut(now)) return false
            close()
            return true
        }

        @Synchronized fun silent(now: Long): Boolean =
            UsbSessionPolicy.isSilent(openedAt, lastTraffic, now)
    }

    private val tick = Runnable { monitor() }

    private fun accessory(): UsbAccessory? =
        usb.accessoryList?.firstOrNull { it.manufacturer == "PhoneHub" && it.model == "PhoneHub USB" }

    fun begin() {
        if (running) return
        running = true
        monitor()
    }

    fun stop() {
        running = false
        handler.removeCallbacks(tick)
        usbNotice(null, false)
        detached()
    }

    private fun usbNotice(accessory: UsbAccessory?, needed: Boolean) {
        if (needed) {
            if (usbNoticeFor == accessory) return
            usbNoticeFor = accessory
            KeepAlive.usbAccessNeeded(service, true)
        } else {
            if (usbNoticeFor == null) return
            usbNoticeFor = null
            KeepAlive.usbAccessNeeded(service, false)
        }
    }

    private fun detached() {
        attached = null
        prompted = null
        retryAt = 0
        failures = 0
        accessoryInactive = false
        closeCurrent()
        status = "Ожидаю подключение ПК по USB"
    }

    private fun closeCurrent() {
        val active = current
        current = null
        active?.close()
    }

    fun requestFromForeground(): Boolean {
        if (!running) return false
        return try {
            val candidate = accessory() ?: return false
            if (!usb.hasPermission(candidate) && prompted != candidate) {
                val reply = PendingIntent.getBroadcast(
                    service, 0, Intent(PERMISSION_CHANGED).setPackage(service.packageName),
                    PendingIntent.FLAG_IMMUTABLE
                )
                usb.requestPermission(candidate, reply)
                prompted = candidate
            }
            true
        } catch (error: RuntimeException) {
            Log.w("PhoneHub", "USB permission request failed", error)
            true
        }
    }

    fun refresh() {
        handler.removeCallbacks(tick)
        monitor()
    }

    fun accessoryDetached() {
        // The freshly attached accessory can compare equal to the old one.
        // Invalidate the open descriptor even if enumeration already shows it again.
        detached()
        refresh()
    }

    fun accessoryAttached() {
        // A new accessory request from the PC is a reason to retry without the silent-session delay.
        accessoryInactive = false
        retryAt = 0
        failures = 0
        refresh()
    }

    private fun monitor() {
        if (!running) return
        try {
            updateConnection()
            monitorError = null
        } catch (error: RuntimeException) {
            if (monitorError != error.javaClass) {
                Log.w("PhoneHub", "USB monitor will retry", error)
                monitorError = error.javaClass
            }
            status = "Повторяю проверку USB."
        } finally {
            if (running) handler.postDelayed(tick, 2000)
        }
    }

    private fun updateConnection() {
        val candidate = accessory()
        if (candidate != attached) {
            val pendingForCandidate = prompted == candidate
            detached()
            attached = candidate
            if (pendingForCandidate) prompted = candidate
        }

        when {
            candidate == null -> {
                status = "Ожидаю подключение ПК по USB"
                usbNotice(null, false)
            }
            !usb.hasPermission(candidate) -> {
                closeCurrent()
                status = "Подтвердите доступ к USB в Android"
                usbNotice(candidate, true)
            }
            else -> {
                usbNotice(null, false)
                if (UsbState.accessoryActive(service) == false) {
                    // Android keeps the last accessory in the list after the phone leaves accessory
                    // mode. Holding its node would block the next accessory request from the PC.
                    accessoryInactive = true
                    closeCurrent()
                    status = "Телефон не в режиме аксессуара. Ожидаю запрос ПК."
                    return
                }
                if (accessoryInactive) {
                    accessoryInactive = false
                    retryAt = 0
                    failures = 0
                }
                supervise(candidate, SystemClock.elapsedRealtime())
            }
        }
    }

    private fun supervise(accessory: UsbAccessory, now: Long) {
        val active = current
        if (active == null) {
            if (now >= retryAt) start(accessory)
            return
        }
        if (active.cancelled) return
        if (active.closeIfStalled(now)) {
            finished(active, accessory)
            return
        }
        if (active.silent(now)) {
            // A session without a single packet cannot be told apart from a stale accessory.
            // Release the node so Android can serve the next accessory request.
            silentSessions++
            lastSilentAtMs = System.currentTimeMillis()
            Log.w("PhoneHub", "USB session received no packet from the PC. Releasing the accessory.")
            closeCurrent()
            retryAt = UsbSessionPolicy.retryAt(now)
            status = "ПК не отвечает по USB. Повторю через минуту."
            return
        }
        val last = active.lastTraffic
        if (last == 0L) return
        failures = 0
        status = if (now - last >= 60000) {
            "USB-сеанс открыт. Ожидаю ПК."
        } else {
            "USB-сеанс на связи"
        }
    }

    private fun start(accessory: UsbAccessory) {
        val channel = Channel()
        current = channel
        status = if (failures == 0) "Открываю USB-сеанс" else "Восстанавливаю USB-сеанс"
        thread(name = "PhoneHub AOA") {
            try {
                check(!channel.cancelled && usb.hasPermission(accessory))
                val fd = usb.openAccessory(accessory) ?: error("Не удалось открыть интерфейс AOA")
                if (channel.attach(fd, SystemClock.elapsedRealtime())) {
                    handler.post {
                        if (current === channel && !channel.cancelled) status = "USB-сеанс открыт. Ожидаю ПК."
                    }
                    val packets = UsbPackets(fd, channel::beginWrite, channel::endWrite)
                    Session(service, packets, { channel.cancelled }) {
                        channel.lastTraffic = SystemClock.elapsedRealtime()
                    }.run()
                }
            } catch (error: Exception) {
                if (!channel.cancelled) Log.w("PhoneHub", "USB session ended", error)
            } finally {
                channel.close()
                handler.post { finished(channel, accessory) }
            }
        }
    }

    private fun finished(channel: Channel, accessory: UsbAccessory) {
        if (current !== channel) return
        current = null
        if (!running || attached != accessory) return
        failures = if (channel.lastTraffic > 0) 1 else (failures + 1).coerceAtMost(5)
        retryAt = SystemClock.elapsedRealtime() + (1000L shl (failures - 1))
        status = "Повторное открытие USB-сеанса"
    }
}
