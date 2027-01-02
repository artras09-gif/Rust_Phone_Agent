package io.phonehub.usb

import android.Manifest
import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.GestureDescription
import android.app.*
import android.content.*
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.Path
import android.hardware.usb.UsbManager
import android.net.Uri
import android.os.*
import android.provider.Settings
import android.view.View
import android.view.accessibility.AccessibilityEvent
import android.widget.*
import java.io.*
import java.util.concurrent.*
import kotlin.concurrent.thread

class Main : Activity() {
    private lateinit var connectionStatus: TextView
    private lateinit var setup: Button
    private lateinit var connectionButton: Button
    private lateinit var batteryButton: Button
    private lateinit var exactAlarmButton: Button
    private lateinit var autostartButton: Button
    private lateinit var hints: TextView
    private val authorization by lazy { TransportAuthorization(this) }
    private var requestUsbOnResume = false
    private val refreshStatus = object : Runnable {
        override fun run() {
            val service = TransportService.active
            val state = Control.state(this@Main)
            val recovery = authorization.state()
            val batteryFree = KeepAlive.ignoringBatteryOptimizations(this@Main)
            val exactAlarms = KeepAlive.canScheduleExactAlarms(this@Main)
            val xiaomi = KeepAlive.isXiaomi()
            setup.visibility = if (state == Control.State.READY) View.GONE else View.VISIBLE
            connectionButton.text = if (recovery == RecoveryState.ENABLED) "Остановить связь" else "Возобновить связь"
            batteryButton.visibility = if (batteryFree) View.GONE else View.VISIBLE
            exactAlarmButton.visibility = if (exactAlarms) View.GONE else View.VISIBLE
            autostartButton.visibility = if (xiaomi) View.VISIBLE else View.GONE
            if (recovery == RecoveryState.ENABLED) {
                if (service == null) {
                    TransportService.ensureStarted(this@Main)
                } else if (requestUsbOnResume && service.requestUsbFromForeground()) {
                    requestUsbOnResume = false
                }
            }
            connectionStatus.text = listOfNotNull(
                when (recovery) {
                    RecoveryState.PAUSED -> "Связь с ПК остановлена."
                    RecoveryState.ENABLED -> service?.connectionStatus()
                        ?: TransportService.startupMessage ?: "Запускаю связь с ПК…"
                },
                state.message,
            ).joinToString("\n")
            hints.text = listOfNotNull(
                if (batteryFree) null else "Android может останавливать связь. Снимите ограничения батареи.",
                if (exactAlarms) null else "Без точных будильников Android 12+ не перезапустит связь в фоне.",
                if (xiaomi) "На Xiaomi включите «Автозапуск» и режим «Без ограничений»." else null,
                if (state == Control.State.READY || service?.accepting != true) null
                else "Управление экраном недоступно, но связь с ПК работает.",
            ).joinToString("\n")
            connectionStatus.postDelayed(this, 2000)
        }
    }

    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        KeepAlive.installCrashGuard(applicationContext)
        if (Build.VERSION.SDK_INT >= 33 && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 1)
        }
        val box = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(48, 96, 48, 48)
        }
        box.addView(TextView(this).apply {
            textSize = 26f
            text = "PhoneHub USB " + packageManager.getPackageInfo(packageName, 0).versionName.orEmpty()
        })
        connectionStatus = TextView(this).apply {
            textSize = 18f
            setPadding(0, 20, 0, 20)
        }
        box.addView(connectionStatus)
        hints = TextView(this).apply {
            textSize = 15f
            setPadding(0, 0, 0, 20)
        }
        box.addView(hints)
        setup = Button(this).apply {
            text = "Настройки службы"
            setOnClickListener { startActivity(Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS)) }
        }
        box.addView(setup)
        connectionButton = Button(this).apply {
            setOnClickListener {
                connectionStatus.removeCallbacks(refreshStatus)
                if (authorization.state() == RecoveryState.ENABLED) {
                    TransportService.pause(this@Main)
                } else if (authorization.resume()) {
                    requestUsbOnResume = true
                    TransportService.ensureStarted(this@Main)
                } else {
                    Toast.makeText(this@Main, "Не удалось сохранить настройку связи", Toast.LENGTH_SHORT).show()
                }
                refreshStatus.run()
            }
        }
        box.addView(connectionButton)
        batteryButton = Button(this).apply {
            text = "Снять ограничения батареи"
            setOnClickListener { openFirst(batteryIntents()) }
        }
        box.addView(batteryButton)
        exactAlarmButton = Button(this).apply {
            text = "Разрешить точные будильники"
            setOnClickListener { openFirst(exactAlarmIntents()) }
        }
        box.addView(exactAlarmButton)
        autostartButton = Button(this).apply {
            text = "Автозапуск (Xiaomi)"
            setOnClickListener { openFirst(autostartIntents()) }
        }
        box.addView(autostartButton)
        setContentView(box)
    }

    private fun batteryIntents() = listOf(
        Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, Uri.parse("package:$packageName")),
        Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS),
        Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:$packageName")),
    )

    private fun exactAlarmIntents() = listOf(
        Intent(Settings.ACTION_REQUEST_SCHEDULE_EXACT_ALARM, Uri.parse("package:$packageName")),
        Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:$packageName")),
    )

    private fun autostartIntents() = listOf(
        Intent("miui.intent.action.OP_AUTO_START"),
        Intent("miui.intent.action.APP_PERM_EDITOR")
            .putExtra("extra_pkgname", packageName)
            .putExtra("extra_package_name", packageName),
        Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:$packageName")),
    )

    private fun openFirst(intents: List<Intent>) {
        for (intent in intents) {
            try {
                startActivity(intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
                return
            } catch (_: ActivityNotFoundException) {
                // Try the next known settings screen.
            } catch (_: SecurityException) {
                // Some vendor screens refuse to open; try the next one.
            }
        }
        Toast.makeText(this, "Откройте настройки приложения вручную", Toast.LENGTH_SHORT).show()
    }

    override fun onResume() {
        super.onResume()
        requestUsbOnResume = true
        refreshStatus.run()
    }

    override fun onPause() {
        connectionStatus.removeCallbacks(refreshStatus)
        super.onPause()
    }
}


class AccessoryAttached : Activity() {
    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        if (intent.action == UsbManager.ACTION_USB_ACCESSORY_ATTACHED) {
            TransportService.ensureStarted(this)
            TransportService.active?.accessoryAttached()
        }
        finish()
    }
}

class Control : AccessibilityService() {
    internal enum class State(val wire: String, val message: String?) {
        READY("ready", null),
        WAITING("waiting", "PhoneHub включён в настройках. Android пока не запустил службу управления."),
        DISABLED("disabled", "Служба PhoneHub выключена в специальных возможностях Android."),
        UNKNOWN("unknown", "Служба управления PhoneHub сейчас недоступна."),
    }

    companion object {
        @Volatile internal var active: Control? = null
            private set

        internal fun state(context: Context): State {
            return when (configured(context)) {
                true -> if (active != null) State.READY else State.WAITING
                false -> State.DISABLED
                null -> State.UNKNOWN
            }
        }

        internal fun configured(context: Context): Boolean? {
            val component = ComponentName(context, Control::class.java)
            return try {
                if (Settings.Secure.getInt(context.contentResolver, Settings.Secure.ACCESSIBILITY_ENABLED, 0) != 1) {
                    return false
                }
                val enabled = Settings.Secure.getString(
                    context.contentResolver, Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES
                )
                enabled?.split(':')?.any { ComponentName.unflattenFromString(it) == component } == true
            } catch (_: RuntimeException) {
                null
            }
        }
    }

    override fun onServiceConnected() {
        super.onServiceConnected()
        active = this
        TransportService.ensureStarted(this)
    }
    override fun onAccessibilityEvent(event: AccessibilityEvent?) {}
    override fun onInterrupt() {}
    override fun onUnbind(intent: Intent?): Boolean {
        if (active === this) active = null
        return super.onUnbind(intent)
    }

    override fun onDestroy() {
        if (active === this) active = null
        super.onDestroy()
    }

    fun setText(text:String, expectedPackage:String?=null) {
        val node=findFocus(android.view.accessibility.AccessibilityNodeInfo.FOCUS_INPUT)
            ?: error("No focused input field")
        try {
            check(node.isEditable && !node.isPassword)
            if(expectedPackage!=null) {
                check(node.packageName?.toString()==expectedPackage) { "Открыто другое приложение" }
            }
            val args=Bundle().apply {
                putCharSequence(android.view.accessibility.AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE,text)
            }
            check(node.performAction(android.view.accessibility.AccessibilityNodeInfo.ACTION_SET_TEXT,args))
        } finally { node.recycle() }
    }
    fun launchApp(pkg:String) {
        require(pkg.matches(Regex("[A-Za-z0-9_]+([.][A-Za-z0-9_]+)+")))
        val intent=packageManager.getLaunchIntentForPackage(pkg) ?: error("App not available")
        startActivity(intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    }
    fun shareFile(uri:android.net.Uri, pkg:String?=null, caption:String="") {
        val intent=Intent(Intent.ACTION_SEND).apply {
            type=contentResolver.getType(uri) ?: "application/octet-stream"
            putExtra(Intent.EXTRA_STREAM,uri)
            if(caption.isNotEmpty()) putExtra(Intent.EXTRA_TEXT,caption)
            if(pkg!=null) setPackage(pkg)
            clipData=ClipData.newRawUri("PhoneHub",uri)
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }
        if(pkg==null) {
            startActivity(Intent.createChooser(intent,"Отправить из PhoneHub").addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        } else {
            startActivity(intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        }
    }
    fun capture():ByteArray {
        val result=CompletableFuture<ByteArray>()
        takeScreenshot(0,mainExecutor,object:TakeScreenshotCallback {
            override fun onFailure(code:Int) { result.completeExceptionally(IOException("Screenshot $code")) }
            override fun onSuccess(s:ScreenshotResult) {
                thread {
                    try {
                        s.hardwareBuffer.use { buffer ->
                            val src=Bitmap.wrapHardwareBuffer(buffer,s.colorSpace)!!
                            val bmp=src.copy(Bitmap.Config.ARGB_8888,false)!!
                            src.recycle()
                            val out=ByteArrayOutputStream()
                            check(bmp.compress(Bitmap.CompressFormat.JPEG,85,out))
                            bmp.recycle()
                            result.complete(out.toByteArray())
                        }
                    } catch(e:Exception) { result.completeExceptionally(e) }
                }
            }
        })
        return result.get(8,TimeUnit.SECONDS)
    }
    fun gesture(parts:List<String>) {
        val p=parts.drop(1).map { it.toInt() }
        val bounds=getSystemService(android.view.WindowManager::class.java).maximumWindowMetrics.bounds
        fun x(i:Int)=p[i].coerceIn(0,10000)*(bounds.width()-1)/10000f
        fun y(i:Int)=p[i].coerceIn(0,10000)*(bounds.height()-1)/10000f
        val swipe = p.size >= 4
        val path=Path().apply { moveTo(x(0),y(1)); if(swipe) lineTo(x(2),y(3)) }
        val duration = when {
            !swipe -> 60L
            p.size >= 5 -> p[4].coerceIn(100, 5000).toLong()
            else -> 320L
        }
        val stroke=GestureDescription.StrokeDescription(path,0,duration)
        val done=CompletableFuture<Boolean>()
        check(dispatchGesture(GestureDescription.Builder().addStroke(stroke).build(),object:GestureResultCallback(){
            override fun onCompleted(g:GestureDescription) { done.complete(true) }
            override fun onCancelled(g:GestureDescription) { done.complete(false) }
        },null))
        check(done.get(3 + duration / 1000,TimeUnit.SECONDS)) { "Gesture cancelled" }
    }
}
