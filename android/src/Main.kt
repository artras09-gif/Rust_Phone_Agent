package io.phonehub.usb

import android.accessibilityservice.*
import android.app.*
import android.content.*
import android.graphics.*
import android.hardware.usb.*
import android.os.*
import android.provider.*
import android.util.Log
import android.view.View
import android.view.accessibility.AccessibilityEvent
import android.widget.*
import java.io.*
import java.util.concurrent.*
import kotlin.concurrent.thread

class Main : Activity() {
    private lateinit var connectionStatus: TextView
    private lateinit var setup: Button
    private var requestUsbOnResume = false
    private val refreshStatus = object : Runnable {
        override fun run() {
            val service = Control.active
            setup.visibility = if (service == null) View.VISIBLE else View.GONE
            if (requestUsbOnResume && service?.requestUsbFromForeground() == true) {
                requestUsbOnResume = false
            }
            connectionStatus.text = service?.connectionStatus() ?: serviceStatus()
            connectionStatus.postDelayed(this, 2000)
        }
    }

    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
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
        setup = Button(this).apply {
            text = "Настройки службы"
            setOnClickListener { startActivity(Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS)) }
        }
        box.addView(setup)
        setContentView(box)
    }

    private fun serviceStatus(): String {
        val ownService = ComponentName(this, Control::class.java)
        val enabled = runCatching {
            Settings.Secure.getString(contentResolver, Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES)
                ?.split(':')?.any { ComponentName.unflattenFromString(it) == ownService } == true
        }.getOrNull()
        return when (enabled) {
            true -> "PhoneHub включён в настройках. Android пока не запустил службу управления."
            false -> "Служба PhoneHub выключена в специальных возможностях Android."
            null -> "Служба управления PhoneHub сейчас недоступна."
        }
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
            Control.active?.refreshUsb()
        }
        finish()
    }
}

class Control : AccessibilityService() {
    companion object { @Volatile var active:Control? = null }
    private lateinit var usbSession: AccessorySession
    private val networkSession = lazy { NetworkSession(this) }
    private val network by networkSession
    internal val commandLock = Any()
    internal val commandJournal by lazy { CommandJournal(this) }
    private var observingUsb = false
    private val usbEvents = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            when (intent.action) {
                UsbManager.ACTION_USB_ACCESSORY_DETACHED -> usbSession.accessoryDetached()
                AccessorySession.PERMISSION_CHANGED -> refreshUsb()
            }
        }
    }
    override fun onServiceConnected() {
        super.onServiceConnected()
        if (!::usbSession.isInitialized) {
            usbSession = AccessorySession(this)
        }
        active = this
        if (!observingUsb) {
            val filter = IntentFilter(UsbManager.ACTION_USB_ACCESSORY_DETACHED).apply {
                addAction(AccessorySession.PERMISSION_CHANGED)
            }
            try {
                if (Build.VERSION.SDK_INT >= 33) registerReceiver(usbEvents, filter, RECEIVER_NOT_EXPORTED)
                else registerReceiver(usbEvents, filter)
                observingUsb = true
            } catch (error: RuntimeException) {
                Log.w("PhoneHub", "USB events unavailable. Using periodic USB checks.", error)
            }
        }
        usbSession.begin()
        network.begin()
    }
    override fun onAccessibilityEvent(event: AccessibilityEvent?) {}
    override fun onInterrupt() {}
    override fun onUnbind(intent: Intent?): Boolean {
        stopSessions()
        return super.onUnbind(intent)
    }

    override fun onDestroy() {
        stopSessions()
        super.onDestroy()
    }

    private fun stopSessions() {
        if (active === this) active = null
        if (observingUsb) {
            observingUsb = false
            runCatching { unregisterReceiver(usbEvents) }
        }
        if (::usbSession.isInitialized) usbSession.stop()
        if (networkSession.isInitialized()) network.stop()
    }
    fun refreshUsb() = usbSession.refresh()
    fun connectionStatus(): String = listOfNotNull(usbSession.status, network.status).joinToString("\n")
    fun configureNetwork(data: String) = network.configure(data)
    fun requestUsbFromForeground() = usbSession.requestFromForeground()

    @Synchronized fun identity():String {
        val prefs=getSharedPreferences("usb_identity", MODE_PRIVATE)
        val existing=prefs.getString("id",null)
        if(existing!=null) return existing
        val id=java.util.UUID.randomUUID().toString()
        check(prefs.edit().putString("id",id).commit())
        return id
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
        val path=Path().apply { moveTo(x(0),y(1)); if(p.size==4) lineTo(x(2),y(3)) }
        val stroke=GestureDescription.StrokeDescription(path,0,if(p.size==4) 320L else 60L)
        val done=CompletableFuture<Boolean>()
        check(dispatchGesture(GestureDescription.Builder().addStroke(stroke).build(),object:GestureResultCallback(){
            override fun onCompleted(g:GestureDescription) { done.complete(true) }
            override fun onCancelled(g:GestureDescription) { done.complete(false) }
        },null))
        check(done.get(3,TimeUnit.SECONDS)) { "Gesture cancelled" }
    }
}
