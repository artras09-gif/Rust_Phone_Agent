package io.phonehub.usb

import android.content.ContentValues
import android.net.Uri
import android.os.*
import android.provider.MediaStore
import java.io.*

internal interface Packets {
    fun read(buffer: ByteArray): Int
    fun write(packet: ByteArray)
}

internal class UsbPackets(
    fd: ParcelFileDescriptor,
    private val beginWrite: () -> Unit,
    private val endWrite: () -> Unit,
) : Packets {
    private val input = FileInputStream(fd.fileDescriptor)
    private val output = FileOutputStream(fd.fileDescriptor)

    override fun read(buffer: ByteArray): Int = input.read(buffer)

    override fun write(packet: ByteArray) {
        beginWrite()
        try {
            output.write(packet)
        } finally {
            endWrite()
        }
    }
}

internal class Session(
    private val service: TransportService,
    private val channel: Packets,
    private val cancelled: () -> Boolean,
    private val traffic: () -> Unit = {},
) {
    private val resolver=service.contentResolver
    private val downloads=MediaStore.Downloads.EXTERNAL_CONTENT_URI
    private val photos=MediaStore.Images.Media.EXTERNAL_CONTENT_URI
    private val control: Control get() = checkNotNull(Control.active) { "Служба управления Android недоступна" }
    private val ui: ScreenUi get() = ScreenUi(control)
    private var pending:Uri?=null
    private var sink:OutputStream?=null
    private fun stopped(): Boolean = !service.accepting || cancelled()
    private fun send(tag:Char,data:ByteArray,count:Int=data.size) {
        require(count<=16000)
        // Odd transfer size forces a USB short packet even for aligned payloads.
        val packet=ByteArray(3+count+count%2)
        packet[0]=tag.code.toByte()
        packet[1]=(count shr 8).toByte()
        packet[2]=count.toByte()
        data.copyInto(packet,3,0,count)
        channel.write(packet)
        traffic()
    }
    private fun stream(source:InputStream) {
        val buf=ByteArray(16000)
        source.use {
            while(true) {
                val n=it.read(buf)
                if(n<0) break
                send('D',buf,n)
            }
        }
        ok()
    }
    private var recording = false
    private var recorded: String? = null

    private fun ok(text: String = "OK") {
        if (recording) recorded = text else send('O', text.toByteArray())
    }

    private fun runOnce(input: String) {
        val id = input.substringBefore(' ')
        val command = input.substringAfter(' ', "")
        require(command.substringBefore(' ') in tracked)
        val result = service.commandJournal.execute(id, command) {
            recording = true
            try {
                execute(command)
                checkNotNull(recorded)
            } finally {
                recording = false
                recorded = null
            }
        }
        ok("$id $result")
    }

    private companion object {
        const val ROUTE_CHECK_NAME = "PhoneHub route check 724.mp4"
        const val ROUTE_CHECK_SIZE = 42126
        const val ROUTE_CHECK_SHA256 = "599e3fba3224b083a0302947bf1bf669052a8320ff92b115a1d35c2a5e9934ec"
        const val COVER_DIRECTORY = "Pictures/PhoneHub/Covers/"
        val coverName = Regex("phonehub-cover-[0-9a-f]{64}\\.jpg")
        val availableWithoutControl = setOf("identity", "agent_version", "features", "command_results", "health")
        val tracked = setOf("tap", "swipe", "click", "tap_node", "tap_point", "check_click", "cover_choose", "studio_content", "studio_refresh", "feed_swipe", "feed_guarded", "lock", "close",
            "share_to", "fill_field", "text_in", "hide_keyboard", "text", "open", "home",
            "back", "recent", "share", "end")
    }
    private fun cleanup() {
        runCatching { sink?.close() }
        sink=null
        pending?.let { runCatching { resolver.delete(it,null,null) } }
        pending=null
    }
    private fun lookup(name: String): Uri = findDownload(name) ?: error("File unavailable")

    private fun findDownload(name: String): Uri? {
        require(name.isNotBlank() && name!="." && name!=".." && '/' !in name && '\\' !in name)
        val id=resolver.query(downloads,arrayOf("_id"),"relative_path=? AND _display_name=?",
            arrayOf("Download/PhoneHub/",name),null)!!.use {
            if (!it.moveToFirst()) return null
            it.getLong(0)
        }
        return Uri.withAppendedPath(downloads,id.toString())
    }

    private fun clearRouteCheck() {
        val uri = findDownload(ROUTE_CHECK_NAME) ?: return
        val bytes = ByteArray(ROUTE_CHECK_SIZE)
        DataInputStream(checkNotNull(resolver.openInputStream(uri))).use {
            it.readFully(bytes)
            check(it.read() == -1) { "Не совпадает размер тестового ролика" }
        }
        val hash = java.security.MessageDigest.getInstance("SHA-256").digest(bytes)
        check(hash.joinToString("") { "%02x".format(it) } == ROUTE_CHECK_SHA256) {
            "Не совпадает содержимое тестового ролика"
        }
        check(resolver.delete(uri, null, null) == 1) { "Не удалось удалить тестовый ролик" }
    }

    private fun beginCover(name: String) {
        require(coverName.matches(name))
        cleanup()
        val uri = checkNotNull(resolver.insert(photos, ContentValues().apply {
            put("_display_name", name)
            put("relative_path", COVER_DIRECTORY)
            put("mime_type", "image/jpeg")
            put("is_pending", 1)
        }))
        pending = uri
        sink = checkNotNull(resolver.openOutputStream(uri))
    }

    private fun dropCover(name: String) {
        require(coverName.matches(name))
        val selection = "relative_path=? AND _display_name=? AND owner_package_name=? AND is_pending=0"
        val args = arrayOf(COVER_DIRECTORY, name, service.packageName)
        val uri = checkNotNull(resolver.query(photos, arrayOf("_id"), selection, args, null)).use {
            if (!it.moveToFirst()) return
            val result = android.content.ContentUris.withAppendedId(photos, it.getLong(0))
            check(!it.moveToNext()) { "В папке PhoneHub несколько обложек с одним именем" }
            result
        }
        val digest = java.security.MessageDigest.getInstance("SHA-256")
        checkNotNull(resolver.openInputStream(uri)).use { input ->
            val buffer = ByteArray(8192)
            var total = 0
            while (true) {
                val n = input.read(buffer)
                if (n < 0) break
                total += n
                check(total <= 20 * 1024 * 1024) { "Обложка не совпадает с файлом PhoneHub" }
                digest.update(buffer, 0, n)
            }
        }
        val hash = digest.digest().joinToString("") { "%02x".format(it) }
        check(name == "phonehub-cover-$hash.jpg") { "Содержимое обложки изменилось" }
        check(resolver.delete(uri, null, null) == 1) { "Не удалось удалить обложку PhoneHub" }
    }
    private fun publishedName(uri:Uri):String {
        return resolver.query(uri,arrayOf("_display_name"),null,null,null)!!.use {
            check(it.moveToFirst()) { "File unavailable" }
            it.getString(0)
        }
    }
    private fun files():String {
        val result=org.json.JSONArray()
        resolver.query(downloads,arrayOf("_display_name","mime_type","_size"),
            "relative_path=? AND is_pending=0",arrayOf("Download/PhoneHub/"),"date_added DESC")?.use { cursor ->
            while(result.length()<200 && cursor.moveToNext()) {
                result.put(org.json.JSONObject().put("name",cursor.getString(0))
                    .put("mime",cursor.getString(1)).put("size",cursor.getLong(2)))
            }
        }
        return result.toString()
    }
    fun run() {
        val buf=ByteArray(16384)
        try {
            while(true) {
                if (stopped()) return
                val n=channel.read(buf)
                if (stopped()) return
                if(n<0) return
                require(n>=3)
                traffic()
                val size=(buf[1].toInt() and 255)*256+(buf[2].toInt() and 255)
                require(size<=16000 && n==3+size+size%2)
                val command = if (buf[0] == 'C'.code.toByte()) {
                    String(buf, 3, size, Charsets.UTF_8)
                } else null
                when (command) {
                    "ping" -> {
                        ok("PhoneHub/1 " + Build.MODEL)
                        continue
                    }
                    "control_status" -> {
                        ok(Control.state(service).wire)
                        continue
                    }
                }
                synchronized(service.commandLock) {
                    if (stopped()) return
                    try {
                        if (command != null) {
                            execute(command)
                        } else {
                            require(buf[0] == 'D'.code.toByte())
                            checkNotNull(sink).write(buf, 3, size)
                            ok()
                        }
                    } catch(e:Exception) {
                        cleanup()
                        if (stopped()) return
                        send('E',e.toString().take(500).toByteArray())
                    }
                }
            }
        } finally { cleanup() }
    }

    private fun execute(command: String) {
        val parts=command.split(" ")
        val operation = parts.first()
        if (operation !in availableWithoutControl) {
            check(Control.active != null) { "Служба управления Android недоступна" }
        }
        when(operation) {
            "identity" -> ok(service.identity())
            "agent_version" -> ok(service.packageManager.getPackageInfo(service.packageName, 0).versionName.orEmpty())
            "features" -> ok("scenario,screen_state,share_to,media_name,projection,selectors_v2,feed_v1,link_inbox,health_v1,editor_v1,feed_guard_v2,usb_watch_v1,usb_background_v1,wss_v1,receipts_v1,route_check_v1,cover_v1,studio_cover_v1,close,control_lifecycle_v1,usb_stale_guard_v1,tap_node_v1,tree_full_v1,tap_point_v1,gesture_ms_v1")
            "run_once" -> runOnce(command.substringAfter(' ', ""))
            "command_results" -> {
                val ids = command.substringAfter(' ', "").split(',')
                ok(org.json.JSONArray(service.commandJournal.applied(ids)).toString())
            }
            "network_setup" -> {
                check(channel is UsbPackets) { "Сетевую привязку можно настроить только по кабелю" }
                service.configureNetwork(command.substringAfter(" "))
                ok("Сетевая привязка получена")
            }
            "preview" -> {
                val frame=ProjectionCapture.frame ?: error("Предпросмотр недоступен")
                stream(frame.inputStream())
            }
            "capture_start" -> {
                val requested=parts.getOrNull(1)
                require(requested=="preview" || requested=="record")
                check(ProjectionCapture.mode=="off") { "Захват уже активен" }
                control.startActivity(android.content.Intent(service,ProjectionRequest::class.java)
                    .putExtra("record",requested=="record")
                    .addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK))
                ok()
            }
            "capture_status" -> ok(org.json.JSONObject()
                .put("mode",ProjectionCapture.mode)
                .put("message",ProjectionCapture.message).toString())
            "capture_stop" -> {
                if(ProjectionCapture.mode in listOf("preview","record")) {
                    service.startService(android.content.Intent(service,ProjectionCapture::class.java)
                        .setAction(ProjectionCapture.STOP))
                }
                ok()
            }
            "links" -> stream(SharedLinks.list(service).byteInputStream())
            "ack_links" -> {
                val payload=org.json.JSONArray(command.substringAfter(" "))
                require(payload.length()<=300)
                val ids=(0 until payload.length()).map { payload.getString(it) }.toSet()
                SharedLinks.acknowledge(service,ids)
                ok()
            }
            "files" -> stream(files().byteInputStream())
            "clear_route_check" -> { clearRouteCheck(); ok() }
            "feed_swipe" -> { ui.swipeFeed(command.substringAfter(" ")); ok() }
            "feed_guarded" -> { ui.guardedFeed(org.json.JSONObject(command.substringAfter(" "))); ok() }
            "health" -> ok(Health.read(service))
            "state" -> ok(ui.state())
            "wake" -> { ui.wake(); ok() }
            "lock" -> { check(control.performGlobalAction(8)); ok() }
            "tree" -> stream(ui.tree().byteInputStream())
            "tree_full" -> stream(ui.fullTree().byteInputStream())
            "tap_point" -> {
                val parts = command.split(' ')
                require(parts.size == 3) { "Нужны координаты точки" }
                ui.tapPoint(parts[1].toInt(), parts[2].toInt())
                ok()
            }
            "cover_tree" -> stream(ui.coverTree().byteInputStream())
            "cover_choose" -> { ui.coverChoose(org.json.JSONObject(command.substringAfter(" "))); ok() }
            "studio_content" -> { ui.studioContent(org.json.JSONObject(command.substringAfter(" "))); ok() }
            "studio_refresh" -> { ui.studioRefresh(); ok() }
            "put_cover" -> { beginCover(command.substringAfter(" ")); ok() }
            "drop_cover" -> { dropCover(command.substringAfter(" ")); ok() }
            "exists" -> ok(if(ui.inspect(command.substringAfter(" "),false)) "yes" else "no")
            "click" -> { check(ui.inspect(command.substringAfter(" "),true)); ok() }
            "tap_node" -> { ui.tapNode(org.json.JSONObject(command.substringAfter(" "))); ok() }
            "check_click" -> { ui.checkClick(org.json.JSONObject(command.substringAfter(" "))); ok() }
            "fixture" -> {
                control.startActivity(android.content.Intent(service,UsbFixture::class.java)
                    .addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK))
                ok()
            }
            "share_to" -> {
                val data=org.json.JSONObject(command.substringAfter(" "))
                control.shareFile(lookup(data.getString("name")),data.getString("package"),data.optString("caption"))
                ok()
            }
            "fill_field" -> { ui.fillEditor(org.json.JSONObject(command.substringAfter(" "))); ok() }
            "text_in" -> {
                val args=org.json.JSONObject(command.substringAfter(" "))
                control.setText(args.getString("value"),args.getString("package"))
                ok()
            }
            "hide_keyboard" -> {
                val accessibility = control
                val ime=accessibility.windows.any { it.type==android.view.accessibility.AccessibilityWindowInfo.TYPE_INPUT_METHOD }
                if(ime) check(accessibility.performGlobalAction(1))
                ok()
            }
            "text" -> { control.setText(command.substringAfter(" ")); ok() }
            "open" -> { control.launchApp(command.substringAfter(" ")); ok() }
            "home","back","recent" -> {
                check(control.performGlobalAction(when(command) { "home" -> 2; "recent" -> 3; else -> 1 }))
                ok()
            }
            "close" -> {
                val pkg = command.substringAfter(' ', "").trim()
                check(control.performGlobalAction(2)) { "Не удалось свернуть приложение" }
                SystemClock.sleep(400)
                if (pkg.matches(Regex("[A-Za-z0-9_]+([.][A-Za-z0-9_]+)+"))) {
                    try {
                        val manager = checkNotNull(service.getSystemService(android.app.ActivityManager::class.java)) {
                            "Менеджер приложений недоступен"
                        }
                        manager.killBackgroundProcesses(pkg)
                    } catch (e: SecurityException) {
                        error("Не удалось закрыть приложение: нет разрешения")
                    }
                }
                ok()
            }
            "tap","swipe" -> { control.gesture(parts); ok() }
            "shot" -> stream(control.capture().inputStream())
            "put","get","share" -> {
                val name=command.substringAfter(" ")
                require(name.isNotBlank() && name!="." && name!=".." && '/' !in name && '\\' !in name)
                if(command.startsWith("put ")) {
                    cleanup()
                    // MediaStore подбирает уникальное имя только для 32 копий и
                    // переименовывает новый файл: старые копии с тем же именем
                    // удаляем, чтобы загрузка сохранила имя и не падала.
                    resolver.delete(downloads,"relative_path=? AND _display_name=? AND owner_package_name=?",
                        arrayOf("Download/PhoneHub/",name,service.packageName))
                    val values=ContentValues().apply {
                        put("_display_name",name)
                        put("relative_path","Download/PhoneHub/")
                        put("is_pending",1)
                    }
                    val mime=android.webkit.MimeTypeMap.getSingleton()
                        .getMimeTypeFromExtension(name.substringAfterLast('.', "").lowercase())
                    if(mime!=null) values.put("mime_type",mime)
                    val uri=resolver.insert(downloads,values)!!
                    pending=uri
                    sink=resolver.openOutputStream(uri)!!
                    ok()
                } else {
                    val uri=lookup(name)
                    if(parts.first()=="share") { control.shareFile(uri); ok() }
                    else stream(resolver.openInputStream(uri)!!)
                }
            }
            "abort_put" -> { cleanup(); ok() }
            "end" -> {
                sink!!.close()
                sink=null
                check(resolver.update(pending!!,ContentValues().apply { put("is_pending",0) },null,null)==1)
                val published=pending!!
                pending=null
                ok("FILE "+publishedName(published))
            }
            else -> error("Unknown command")
        }
    }
}
