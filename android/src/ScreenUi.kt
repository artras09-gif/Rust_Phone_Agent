package io.phonehub.usb

import android.accessibilityservice.AccessibilityService
import android.app.Activity
import android.app.KeyguardManager
import android.content.Context
import android.content.Intent
import android.graphics.Rect
import android.os.Bundle
import android.os.PowerManager
import android.view.accessibility.AccessibilityNodeInfo
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.TextView
import org.json.JSONArray
import org.json.JSONObject
import java.util.ArrayDeque
import kotlin.math.abs

private const val STUDIO = "com.google.android.apps.youtube.creator"

class ScreenUi(private val service: Control) {
    private fun power() = service.getSystemService(PowerManager::class.java)
    private fun keyguard() = service.getSystemService(KeyguardManager::class.java)

    fun state(): String = JSONObject()
        .put("screen", power().isInteractive)
        .put("locked", keyguard().isKeyguardLocked)
        .put("package", service.rootInActiveWindow?.packageName?.toString() ?: "")
        .toString()

    fun wake() {
        if (power().isInteractive) return
        service.startActivity(Intent(service, WakeScreen::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    }

    private fun nodes(expectedPackage: String? = null): List<AccessibilityNodeInfo> {
        check(power().isInteractive) { "Экран выключен" }
        check(!keyguard().isKeyguardLocked) { "Телефон заблокирован" }
        val root = service.rootInActiveWindow ?: return emptyList()
        if (expectedPackage != null && root.packageName?.toString() != expectedPackage) {
            return emptyList()
        }
        val result = ArrayList<AccessibilityNodeInfo>()
        val pending = ArrayDeque<AccessibilityNodeInfo>()
        pending.add(root)
        while (pending.isNotEmpty() && result.size < 1000) {
            val node = pending.removeFirst()
            result.add(node)
            for (i in 0 until node.childCount.coerceAtMost(100)) {
                if (result.size + pending.size >= 1000) break
                node.getChild(i)?.let(pending::addLast)
            }
        }
        return result
    }

    private fun matches(selector: JSONObject, snapshot: List<AccessibilityNodeInfo>? = null): List<AccessibilityNodeInfo> {
        val pkg = selector.getString("package")
        val id = selector.optString("id")
        val text = selector.optString("text")
        val contains = selector.optString("contains")
        val desc = selector.optString("description")
        val substring = selector.optString("description_contains")
        val cls = selector.optString("class_contains")
        val checkClickable = selector.has("clickable")
        require(pkg.isNotEmpty() && listOf(id,text,contains,desc,substring,cls).any { it.isNotBlank() })
        return (snapshot ?: nodes(pkg)).filter { node ->
            val labelText=node.text?.toString().orEmpty()
            val description=node.contentDescription?.toString().orEmpty()
            val resourceId=node.viewIdResourceName.orEmpty()
            node.isVisibleToUser && !node.isPassword && node.packageName?.toString() == pkg &&
                (!checkClickable || selector.getBoolean("clickable")==node.isClickable) &&
                (id.isEmpty() || resourceId==id || (!id.contains('/') && resourceId.substringAfterLast('/')==id)) &&
                (text.isEmpty() || labelText.equals(text,true) || description.equals(text,true)) &&
                (contains.isEmpty() || labelText.contains(contains,true) || description.contains(contains,true)) &&
                (desc.isEmpty() || description.equals(desc,true)) &&
                (substring.isEmpty() || description.contains(substring,true)) &&
                (cls.isEmpty() || node.className?.toString()?.contains(cls,true)==true)
        }
    }

    fun inspect(label: String, click: Boolean): Boolean = inspect(JSONObject(label), click)

    fun checkClick(request: JSONObject) {
        inspect(request.getJSONObject("selector"), true, blockedSelectors(request))
    }

    private fun blockedSelectors(request: JSONObject): List<JSONObject> {
        val blocked = request.getJSONArray("blocked")
        require(blocked.length() in 1..80)
        return List(blocked.length()) { blocked.getJSONObject(it) }
    }

    private fun inspect(selector: JSONObject, click: Boolean, blocked: List<JSONObject> = emptyList()): Boolean {
        val pkg = selector.getString("package")
        val snapshot = if (blocked.isEmpty()) null else nodes(pkg)
        val candidates = matches(selector, snapshot)
        if (!click) return candidates.isNotEmpty()
        check(candidates.size == 1) { if (candidates.isEmpty()) "Элемент не найден" else "Несколько подходящих элементов" }
        val node = clickTarget(candidates.single(), pkg) ?: error("Элемент нельзя нажать")
        performClick(node, pkg, snapshot, blocked)
        return true
    }

    private fun performClick(
        node: AccessibilityNodeInfo,
        pkg: String,
        snapshot: List<AccessibilityNodeInfo>?,
        blocked: List<JSONObject>,
    ) {
        check(blocked.none { forbidden ->
            matches(forbidden, snapshot).any { it == node || clickTarget(it, pkg) == node }
        }) { "Остановлено нажатие кнопки публикации" }
        check(node.performAction(AccessibilityNodeInfo.ACTION_CLICK)) { "Нажатие отклонено" }
    }

    private fun clickTarget(node: AccessibilityNodeInfo, pkg: String): AccessibilityNodeInfo? =
        generateSequence(node) { it.parent }.take(6)
            .takeWhile { it.packageName?.toString() == pkg }
            .firstOrNull { it.isClickable && it.isEnabled && it.isVisibleToUser }

    private fun boundsOf(node: AccessibilityNodeInfo): Rect = Rect().apply { node.getBoundsInScreen(this) }

    fun coverTree(): String {
        val snapshot = nodes()
        val pkg = snapshot.firstOrNull()?.packageName?.toString().orEmpty()
        val cells = JSONArray()
        for (node in snapshot) {
            if (node.packageName?.toString() != pkg || !node.isVisibleToUser || node.isPassword) continue
            val bounds = boundsOf(node)
            if (bounds.left < 0 || bounds.top < 0 || bounds.width() < 24 || bounds.height() < 24) continue
            val id = node.viewIdResourceName.orEmpty()
            val kind = node.className?.toString().orEmpty()
            cells.put(JSONObject()
                .put("bounds", JSONArray(listOf(bounds.left, bounds.top, bounds.right, bounds.bottom)))
                .put("text", node.text?.toString().orEmpty().take(250))
                .put("description", node.contentDescription?.toString().orEmpty().take(250))
                .put("image", kind.contains("Image", true) || kind.contains("Texture", true) ||
                    listOf("thumbnail", "preview", "cover_photo").any { id.contains(it, true) } ||
                    (node.isClickable && node.text.isNullOrBlank()))
                .put("id", id))
            if (cells.length() >= 350) break
        }
        return JSONObject().put("package", pkg).put("nodes", cells).toString()
    }

    fun coverChoose(request: JSONObject) {
        val pkg = request.getString("package")
        require(pkg in setOf("com.zhiliaoapp.musically", "com.instagram.android", STUDIO,
            "com.google.android.providers.media.module", "com.android.providers.media.module",
            "com.google.android.documentsui", "com.android.documentsui", "com.miui.gallery"))
        val coordinates = request.getJSONArray("bounds")
        require(coordinates.length() == 4)
        val bounds = Rect(coordinates.getInt(0), coordinates.getInt(1), coordinates.getInt(2), coordinates.getInt(3))
        require(bounds.left >= 0 && bounds.top >= 0 && bounds.width() >= 24 && bounds.height() >= 24)
        val snapshot = nodes(pkg)
        val controls = snapshot.asSequence()
            .filter { it.packageName?.toString() == pkg && it.isVisibleToUser && !it.isPassword && boundsOf(it) == bounds }
            .mapNotNull { clickTarget(it, pkg) }
            .filter {
                val target = boundsOf(it)
                target.contains(bounds) && target.width() <= bounds.width() + 16 && target.height() <= bounds.height() + 16
            }
            .distinct().toList()
        check(controls.size == 1) { "Клетка галереи изменилась или неоднозначна" }
        performClick(controls.single(), pkg, snapshot, blockedSelectors(request))
    }

    fun studioContent(request: JSONObject) {
        val snapshot = nodes(STUDIO)
        val root = boundsOf(snapshot.firstOrNull() ?: error("Studio не открыта"))
        val width = root.width()
        val height = root.height()
        check(width > 0 && height > width) { "Нижняя панель Studio не подтверждена" }
        val tabs = snapshot.filter { node ->
            val bounds = boundsOf(node)
            node.packageName?.toString() == STUDIO && !node.isPassword && node.isVisibleToUser &&
                bounds.top - root.top >= height * 85 / 100 && bounds.bottom <= root.bottom &&
                bounds.height() in (height / 40)..(height / 10) &&
                bounds.width() in (width * 16 / 100)..(width * 23 / 100)
        }.groupBy { node -> ((boundsOf(node).centerX() - root.left) * 5 / width).coerceIn(0, 4) }
        check(tabs.size == 5 && tabs.all { (index, group) ->
            group.any { abs(boundsOf(it).centerX() - root.left - (2 * index + 1) * width / 10) <= width / 25 }
        }) { "Пять вкладок Studio не подтверждены" }
        val content = tabs.getValue(1).mapNotNull { clickTarget(it, STUDIO) }.distinct().singleOrNull()
            ?: error("Вторая вкладка Studio не найдена однозначно")
        check(content in tabs.getValue(1)) { "Кнопка «Контент» вышла за границы вкладки" }
        performClick(content, STUDIO, snapshot, blockedSelectors(request))
    }

    fun studioRefresh() {
        check(nodes(STUDIO).any { node ->
            node.packageName?.toString() == STUDIO && node.isVisibleToUser && node.isSelected &&
                listOf(node.text, node.contentDescription).any { it?.toString() in setOf("Shorts", "YouTube Shorts") }
        }) { "Список Shorts больше не открыт" }
        service.gesture(listOf("swipe", "5000", "3000", "5000", "6600"))
    }

    fun fillEditor(request:JSONObject){
        val selector=request.getJSONObject("selector")
        val text=request.getString("value")
        require(text.length<=8000)
        val matching=matches(selector)
        check(matching.size==1) { if(matching.isEmpty()) "Поле не найдено" else "Несколько полей подходят" }
        val parent=matching.single()
        val packageName=selector.getString("package")
        val found=ArrayList<AccessibilityNodeInfo>()
        val pending=ArrayDeque<AccessibilityNodeInfo>()
        pending.add(parent)
        var visited=0
        while(pending.isNotEmpty() && visited++<100){
            val node=pending.removeFirst()
            if(node.packageName?.toString()!=packageName || !node.isVisibleToUser || node.isPassword) continue
            if(node.isEditable && node.isEnabled) found.add(node)
            else for(i in 0 until node.childCount.coerceAtMost(25)) node.getChild(i)?.let(pending::addLast)
        }
        check(found.size==1) { "Не найдено однозначное редактируемое поле" }
        val input=found.single()
        val bundle=Bundle().apply {
            putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE,text)
        }
        check(input.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT,bundle)) { "Ввод не принят редактором" }
        repeat(5) {
            if(input.refresh() && input.text?.toString().orEmpty()==text)return
            android.os.SystemClock.sleep(100)
        }
        error("Редактор не подтвердил введённый текст")
    }


    fun guardedFeed(args: JSONObject) {
        val pkg = args.getString("package")
        require(pkg in setOf("com.zhiliaoapp.musically", "com.google.android.youtube", "com.instagram.android"))
        val action = args.getString("action")
        require(action == "swipe" || action == "back")
        val expectedId = args.optString("id")
        val expectedText = args.optString("text").trim()
        val expectedDescription = args.optString("description").trim()
        require(listOf(expectedId, expectedText, expectedDescription).any { it.isNotEmpty() })
        fun list(key: String): Set<String> {
            val array = args.getJSONArray(key)
            require(array.length() <= 100)
            return (0 until array.length()).map { array.getString(it).lowercase(java.util.Locale.ROOT) }.toSet()
        }
        val denyIds = list("deny_ids")
        val denyLabels = list("deny_labels")
        val visible = nodes(pkg).filter { it.packageName?.toString() == pkg && it.isVisibleToUser && !it.isPassword }
        check(visible.isNotEmpty()) { "Экран ленты больше недоступен" }
        check(visible.none {
            val resource = it.viewIdResourceName.orEmpty().substringAfterLast('/').lowercase(java.util.Locale.ROOT)
            val text = it.text?.toString().orEmpty().trim().lowercase(java.util.Locale.ROOT)
            val desc = it.contentDescription?.toString().orEmpty().trim().lowercase(java.util.Locale.ROOT)
            resource in denyIds || text in denyLabels || desc in denyLabels
        }) { "Поверх ленты открыт другой экран" }
        check(visible.any {
            it.isSelected == args.optBoolean("selected") &&
                (expectedId.isEmpty() || it.viewIdResourceName == expectedId) &&
                (expectedText.isEmpty() || it.text?.toString().orEmpty().take(250).trim() == expectedText) &&
                (expectedDescription.isEmpty() || it.contentDescription?.toString().orEmpty().take(250).trim() == expectedDescription)
        }) { "Последний признак ленты или панели изменился" }
        check(power().isInteractive && !keyguard().isKeyguardLocked &&
            service.rootInActiveWindow?.packageName?.toString() == pkg) { "Экран изменился перед действием" }
        if (action == "swipe") {
            swipeFeed(pkg)
        } else {
            check(service.performGlobalAction(AccessibilityService.GLOBAL_ACTION_BACK))
        }
    }


    fun swipeFeed(pkg:String) {
        require(pkg in setOf("com.zhiliaoapp.musically","com.google.android.youtube","com.instagram.android"))
        check(power().isInteractive && !keyguard().isKeyguardLocked) { "Экран недоступен" }
        check(service.rootInActiveWindow?.packageName?.toString()==pkg) { "Перед свайпом открыто другое приложение" }
        service.gesture(listOf("swipe","5000","7800","5000","2600"))
    }

    fun tree(): String {
        val output = JSONArray()
        for (node in nodes()) {
            if (!node.isVisibleToUser || node.isPassword) continue
            val label = node.text?.toString().orEmpty().take(250)
            val desc = node.contentDescription?.toString().orEmpty().take(250)
            val id = node.viewIdResourceName.orEmpty()
            if (label.isEmpty() && desc.isEmpty() && id.isEmpty()) continue
            output.put(JSONObject()
                .put("package", node.packageName?.toString().orEmpty())
                .put("id", id).put("text", label).put("description", desc)
                .put("clickable", node.isClickable).put("editable", node.isEditable).put("selected",node.isSelected))
            if (output.length() >= 350) break
        }
        return output.toString()
    }
}

class WakeScreen : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setTurnScreenOn(true)
        setContentView(android.view.View(this))
    }
    override fun onResume() {
        super.onResume()
        window.decorView.postDelayed({ finish() }, 500)
    }
}

class UsbFixture : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val box = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(36, 90, 36, 36)
        }
        val input = EditText(this).apply { hint = "Тестовое поле PhoneHub" }
        val result = TextView(this).apply { text = "Ожидает теста" }
        box.addView(input)
        box.addView(Button(this).apply {
            text = "Проверить ввод"
            setOnClickListener { result.text = "Результат: " + input.text }
        })
        box.addView(result)
        setContentView(box)
        input.requestFocus()
    }
}
