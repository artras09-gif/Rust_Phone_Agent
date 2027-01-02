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
        val active = service.rootInActiveWindow ?: return emptyList()
        val activePackage = active.packageName?.toString()
        if (expectedPackage != null && activePackage != expectedPackage) {
            return emptyList()
        }
        val roots = ArrayList<AccessibilityNodeInfo>()
        roots.add(active)
        // Всплывающие меню и подсказки приложение рисует в отдельных нефокусируемых
        // окнах: в корень активного окна они не попадают, и без обхода агент их не
        // видит. Окна других приложений и системные панели не нужны.
        for (window in service.windows.orEmpty().sortedByDescending { it.layer }) {
            val root = window.root ?: continue
            if (root.windowId != active.windowId && root.packageName?.toString() == activePackage) {
                roots.add(root)
            }
        }
        val result = ArrayList<AccessibilityNodeInfo>()
        val pending = ArrayDeque<AccessibilityNodeInfo>()
        for (root in roots) pending.addLast(root)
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

    // Нажать по координатам центра элемента. Нужно там, где элемент есть, но
    // нажать его действием доступности нельзя: у кнопки нет признака нажимаемости
    // или нажимаемого предка. Кнопку публикации так нажимать нельзя.
    fun tapNode(selector: JSONObject) {
        val candidates = matches(selector)
        check(candidates.size == 1) { if (candidates.isEmpty()) "Элемент не найден" else "Несколько подходящих элементов" }
        val node = candidates.single()
        val labels = listOf(node.text?.toString().orEmpty(), node.contentDescription?.toString().orEmpty())
            .map { it.trim().lowercase(java.util.Locale.ROOT) }
        check(labels.none { it in setOf("опубликовать", "publish", "post", "publicar") }) {
            "Нажатие по координатам запрещено для кнопки публикации"
        }
        val bounds = boundsOf(node)
        val screen = service.getSystemService(android.view.WindowManager::class.java).maximumWindowMetrics.bounds
        check(bounds.width() > 0 && bounds.height() > 0 && bounds.left >= 0 && bounds.top >= 0 &&
            bounds.right <= screen.width() && bounds.bottom <= screen.height()) { "Элемент за пределами экрана" }
        val x = (bounds.centerX() * 10000 + screen.width() / 2) / screen.width()
        val y = (bounds.centerY() * 10000 + screen.height() / 2) / screen.height()
        service.gesture(listOf("tap", x.toString(), y.toString()))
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
        // Всплывающее окно поверх приложения идёт первым: это то, что сейчас на
        // экране. Сортировка устойчивая, порядок внутри окна не меняется.
        val activeWindow = service.rootInActiveWindow?.windowId
        val ordered = nodes().sortedBy { if (it.windowId == activeWindow) 1 else 0 }
        for (node in ordered) {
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

    private val FULL_TYPES = setOf(
        android.view.accessibility.AccessibilityWindowInfo.TYPE_APPLICATION,
        android.view.accessibility.AccessibilityWindowInfo.TYPE_SYSTEM,
        android.view.accessibility.AccessibilityWindowInfo.TYPE_ACCESSIBILITY_OVERLAY
    )

    private fun typeName(type: Int): String = when (type) {
        android.view.accessibility.AccessibilityWindowInfo.TYPE_APPLICATION -> "application"
        android.view.accessibility.AccessibilityWindowInfo.TYPE_SYSTEM -> "system"
        android.view.accessibility.AccessibilityWindowInfo.TYPE_ACCESSIBILITY_OVERLAY -> "accessibility_overlay"
        else -> "other"
    }

    private fun fullWindows(): List<android.view.accessibility.AccessibilityWindowInfo> {
        val screen = service.getSystemService(android.view.WindowManager::class.java).maximumWindowMetrics.bounds
        return service.windows.orEmpty()
            .filter { window ->
                val frame = Rect().apply { window.getBoundsInScreen(this) }
                // Строки состояния и навигации в полное дерево не входят: это шум.
                val panel = frame.width() >= screen.width() * 9 / 10 &&
                    frame.height() <= screen.height() / 15 &&
                    (frame.top <= 0 || frame.bottom >= screen.height())
                window.type in FULL_TYPES && window.root != null && !panel
            }
            .sortedByDescending { it.layer }
    }

    /// Полное дерево экрана: все окна приложений и системные окна с границами.
    /// Нужно модели, чтобы видеть плашки и плавающие окна, которых нет в
    /// дереве активного приложения.
    fun fullTree(): String {
        val screen = service.getSystemService(android.view.WindowManager::class.java).maximumWindowMetrics.bounds
        val active = service.rootInActiveWindow?.windowId ?: -1
        val windows = JSONArray()
        val nodes = JSONArray()
        for (window in fullWindows()) {
            val root = window.root ?: continue
            val frame = Rect().apply { window.getBoundsInScreen(this) }
            windows.put(JSONObject()
                .put("id", window.id)
                .put("package", root.packageName?.toString().orEmpty())
                .put("type", typeName(window.type))
                .put("layer", window.layer)
                .put("active", window.id == active)
                .put("bounds", JSONArray(listOf(frame.left, frame.top, frame.right, frame.bottom))))
            val pending = ArrayDeque<AccessibilityNodeInfo>()
            pending.addLast(root)
            var visited = 0
            while (pending.isNotEmpty() && visited++ < 1000 && nodes.length() < 350) {
                val node = pending.removeFirst()
                if (!node.isVisibleToUser || node.isPassword) continue
                val bounds = boundsOf(node)
                val label = node.text?.toString().orEmpty().take(250)
                val desc = node.contentDescription?.toString().orEmpty().take(250)
                val id = node.viewIdResourceName.orEmpty()
                if (label.isNotEmpty() || desc.isNotEmpty() || id.isNotEmpty() || node.isClickable) {
                    nodes.put(JSONObject()
                        .put("package", node.packageName?.toString().orEmpty())
                        .put("id", id).put("text", label).put("description", desc)
                        .put("clickable", node.isClickable).put("editable", node.isEditable)
                        .put("selected", node.isSelected)
                        .put("bounds", JSONArray(listOf(bounds.left, bounds.top, bounds.right, bounds.bottom)))
                        .put("window", window.id))
                }
                for (i in 0 until node.childCount.coerceAtMost(100)) node.getChild(i)?.let(pending::addLast)
            }
        }
        return JSONObject()
            .put("screen", JSONArray(listOf(screen.width(), screen.height())))
            .put("active", active)
            .put("windows", windows)
            .put("nodes", nodes)
            .toString()
    }

    private val POINT_FORBIDDEN = listOf(
        "опубликов", "publish", "post", "отправить", "поделиться", "share", "загрузить", "upload",
        "далее", "next", "готово", "done", "сохранить", "save", "удалить", "delete",
        "разрешить", "allow", "купить", "buy", "оплат", "pay", "войти", "sign in", "log in"
    )

    private fun hitNode(px: Int, py: Int): AccessibilityNodeInfo? {
        for (window in fullWindows()) {
            val root = window.root ?: continue
            var best: AccessibilityNodeInfo? = null
            var bestArea = Long.MAX_VALUE
            val pending = ArrayDeque<AccessibilityNodeInfo>()
            pending.addLast(root)
            var visited = 0
            while (pending.isNotEmpty() && visited++ < 1000) {
                val node = pending.removeFirst()
                val bounds = boundsOf(node)
                if (node.isVisibleToUser && !node.isPassword && bounds.contains(px, py)) {
                    val area = bounds.width().toLong() * bounds.height().toLong()
                    if (area < bestArea) {
                        best = node
                        bestArea = area
                    }
                }
                for (i in 0 until node.childCount.coerceAtMost(100)) node.getChild(i)?.let(pending::addLast)
            }
            if (best != null) return best
        }
        return null
    }

    /// Нажать по координатам экрана в единицах 0–10000. Кнопки публикации,
    /// отправки, удаления, оплаты, входа и выдачи прав под точкой запрещены.
    fun tapPoint(x: Int, y: Int) {
        check(power().isInteractive) { "Экран выключен" }
        check(!keyguard().isKeyguardLocked) { "Телефон заблокирован" }
        val screen = service.getSystemService(android.view.WindowManager::class.java).maximumWindowMetrics.bounds
        val px = x.coerceIn(0, 10000) * (screen.width() - 1) / 10000
        val py = y.coerceIn(0, 10000) * (screen.height() - 1) / 10000
        val hit = hitNode(px, py)
        if (hit != null) {
            val bad = generateSequence(hit) { it.parent }.take(4)
                .flatMap { listOf(it.text?.toString().orEmpty(), it.contentDescription?.toString().orEmpty()) }
                .map { it.trim().lowercase(java.util.Locale.ROOT) }
                .firstOrNull { label -> POINT_FORBIDDEN.any { label.contains(it) } }
            check(bad == null) { "Нажатие по координатам запрещено: под точкой «$bad»" }
        }
        service.gesture(listOf("tap", x.toString(), y.toString()))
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
