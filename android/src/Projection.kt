package io.phonehub.usb

import android.app.*
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.graphics.Bitmap
import android.graphics.PixelFormat
import android.hardware.display.DisplayManager
import android.hardware.display.VirtualDisplay
import android.media.ImageReader
import android.media.MediaRecorder
import android.media.projection.MediaProjection
import android.media.projection.MediaProjectionConfig
import android.media.projection.MediaProjectionManager
import android.os.*
import android.provider.MediaStore
import android.content.ContentValues
import android.view.WindowManager
import android.widget.Toast
import java.io.ByteArrayOutputStream
import java.io.File
import java.util.concurrent.TimeUnit

class ProjectionRequest : Activity() {
    private val recording get() = intent.getBooleanExtra("record", false)
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (savedInstanceState != null) return
        val manager = getSystemService(MediaProjectionManager::class.java)
        val prompt = if (Build.VERSION.SDK_INT >= 34)
            manager.createScreenCaptureIntent(MediaProjectionConfig.createConfigForDefaultDisplay())
        else manager.createScreenCaptureIntent()
        startActivityForResult(prompt, 1)
    }
    @Deprecated("Retained for the platform capture consent activity")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        if (requestCode == 1 && resultCode == RESULT_OK && data != null && TransportService.active?.accepting == true) {
            startForegroundService(Intent(this, ProjectionCapture::class.java)
                .putExtra("record", recording)
                .putExtra("consent", data))
        }
        finish()
    }
}

class ProjectionCapture : Service() {
    companion object {
        @Volatile var mode = "off"
            private set
        @Volatile var message = ""
            private set
        @Volatile var frame: ByteArray? = null
            private set
        const val STOP = "io.phonehub.usb.STOP_CAPTURE"
    }

    private val handler = Handler(Looper.getMainLooper())
    private var worker: HandlerThread? = null
    private var projection: MediaProjection? = null
    private var display: VirtualDisplay? = null
    private var reader: ImageReader? = null
    private var recorder: MediaRecorder? = null
    private var pendingVideo: File? = null
    private var capturedWidth = 0
    private var capturedHeight = 0
    private var density = 0
    private var stopping = false
    private var lastFrameAt = 0L

    private val callback = object : MediaProjection.Callback() {
        override fun onStop() { finishCapture() }
        override fun onCapturedContentResize(width: Int, height: Int) {
            if (mode == "preview" && capturedWidth > 0) {
                val (w,h) = normalizedSize(width,height)
                if (w != capturedWidth || h != capturedHeight) {
                    try {
                        frame = null
                        val newReader = makeReader(w,h)
                        display?.resize(w,h,density)
                        display?.surface = newReader.surface
                        reader?.close()
                        reader = newReader
                        capturedWidth = w
                        capturedHeight = h
                    } catch (e: Exception) {
                        message = e.message ?: "Не удалось изменить размер захвата"
                        finishCapture()
                    }
                }
            }
        }
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == STOP) {
            finishCapture()
            return START_NOT_STICKY
        }
        if (projection != null || stopping) return START_NOT_STICKY
        val manager = getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(NotificationChannel(
            "phonehub_capture", "Захват экрана PhoneHub", NotificationManager.IMPORTANCE_LOW))
        val stop = PendingIntent.getService(this, 1, Intent(this, ProjectionCapture::class.java).setAction(STOP),
            PendingIntent.FLAG_IMMUTABLE)
        val recording = intent?.getBooleanExtra("record",false) == true
        val notification = Notification.Builder(this,"phonehub_capture")
            .setSmallIcon(android.R.drawable.ic_menu_camera)
            .setContentTitle(if(recording) "PhoneHub записывает экран" else "PhoneHub передаёт экран по USB")
            .addAction(Notification.Action.Builder(null,"Остановить",stop).build())
            .setOngoing(true).build()
        startForeground(23,notification,ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION)
        message = ""
        try {
            @Suppress("DEPRECATION")
            val consent = intent?.getParcelableExtra<Intent>("consent") ?: error("Android не выдал разрешение")
            val capture = getSystemService(MediaProjectionManager::class.java)
                .getMediaProjection(Activity.RESULT_OK,consent) ?: error("Захват недоступен")
            projection = capture
            capture.registerCallback(callback,handler)
            val bounds = getSystemService(WindowManager::class.java).maximumWindowMetrics.bounds
            density = resources.configuration.densityDpi
            val (w,h) = normalizedSize(bounds.width(),bounds.height())
            capturedWidth = w
            capturedHeight = h
            val surface = if (recording) {
                val file = File.createTempFile("record-", ".mp4",cacheDir)
                pendingVideo = file
                @Suppress("DEPRECATION")
                val encoder = if(Build.VERSION.SDK_INT >= 31) MediaRecorder(this) else MediaRecorder()
                recorder = encoder
                encoder.setVideoSource(MediaRecorder.VideoSource.SURFACE)
                encoder.setOutputFormat(MediaRecorder.OutputFormat.MPEG_4)
                encoder.setVideoEncoder(MediaRecorder.VideoEncoder.H264)
                encoder.setVideoSize(w,h)
                encoder.setVideoFrameRate(24)
                encoder.setVideoEncodingBitRate(3_000_000)
                encoder.setMaxDuration(TimeUnit.MINUTES.toMillis(30).toInt())
                encoder.setOnInfoListener { _,what,_ ->
                    if(what==MediaRecorder.MEDIA_RECORDER_INFO_MAX_DURATION_REACHED) finishCapture()
                }
                encoder.setOutputFile(file.absolutePath)
                encoder.prepare()
                encoder.surface
            } else {
                worker = HandlerThread("PhoneHub preview").apply { start() }
                makeReader(w,h).also { reader = it }.surface
            }
            display = capture.createVirtualDisplay("PhoneHub",w,h,density,
                DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR,surface,null,handler)
                ?: error("Виртуальный экран недоступен")
            recorder?.start()
            mode = if(recording) "record" else "preview"
        } catch(e: Exception) {
            message = e.message ?: "Не удалось запустить захват"
            finishCapture()
        }
        return START_NOT_STICKY
    }

    private fun normalizedSize(width: Int, height: Int): Pair<Int, Int> {
        val scale = minOf(1f, 960f / maxOf(width,height))
        return Pair(((width*scale).toInt() and -2).coerceAtLeast(2),
            ((height*scale).toInt() and -2).coerceAtLeast(2))
    }

    private fun makeReader(width: Int, height: Int): ImageReader {
        val captureHandler = Handler(worker!!.looper)
        return ImageReader.newInstance(width,height,PixelFormat.RGBA_8888,3).apply {
            setOnImageAvailableListener({ source ->
                try {
                    source.acquireLatestImage()?.use { image ->
                        val now = SystemClock.elapsedRealtime()
                        if (now-lastFrameAt < 120 || mode != "preview") return@use
                        lastFrameAt = now
                        val plane = image.planes[0]
                        val padded = plane.rowStride / plane.pixelStride
                        val full = Bitmap.createBitmap(padded,height,Bitmap.Config.ARGB_8888)
                        try {
                            full.copyPixelsFromBuffer(plane.buffer)
                            val imageBitmap = Bitmap.createBitmap(full,0,0,width,height)
                            try {
                                val data = ByteArrayOutputStream()
                                if(imageBitmap.compress(Bitmap.CompressFormat.JPEG,72,data) && mode=="preview") frame=data.toByteArray()
                            } finally { if(imageBitmap !== full) imageBitmap.recycle() }
                        } finally { full.recycle() }
                    }
                } catch (_: IllegalStateException) {
                    // The image reader may have been closed during shutdown or rotation.
                }
            },captureHandler)
        }
    }

    private fun finishCapture() {
        if(stopping) return
        stopping = true
        val previousMode = mode
        mode = "off"
        frame = null
        val encoder = recorder
        val video = pendingVideo
        recorder = null
        pendingVideo = null
        val finalized = previousMode == "record" && runCatching { encoder?.stop(); true }.getOrDefault(false)
        runCatching { encoder?.release() }
        runCatching { display?.release() }
        runCatching { reader?.close() }
        worker?.quitSafely()
        projection?.unregisterCallback(callback)
        projection?.stop()
        projection = null
        if(video != null && finalized) {
            mode = "saving"
            kotlin.concurrent.thread(name="PhoneHub save recording") {
                val result=runCatching { saveVideo(video) }
                if(result.isSuccess) video.delete()
                handler.post {
                    message=result.getOrElse {
                        "Запись не сохранена в Download. Копия осталась в хранилище приложения."
                    }
                    mode="off"
                    Toast.makeText(this,message,Toast.LENGTH_LONG).show()
                    stopSelf()
                }
            }
        } else {
            video?.delete()
            if(previousMode=="record" && message.isEmpty()) message="Запись слишком короткая"
            stopSelf()
        }
    }

    private fun saveVideo(video: File): String {
        val name = "PhoneHub-" + System.currentTimeMillis() + ".mp4"
        val values = ContentValues().apply {
            put("_display_name",name)
            put("mime_type","video/mp4")
            put("relative_path","Download/PhoneHub/")
            put("is_pending",1)
        }
        val uri = contentResolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI,values)
            ?: error("Не удалось создать файл записи")
        try {
            val sink = contentResolver.openOutputStream(uri) ?: error("Файл записи недоступен")
            sink.use { output -> video.inputStream().use { it.copyTo(output) } }
            check(contentResolver.update(uri,ContentValues().apply { put("is_pending",0) },null,null)==1)
            return name
        } catch(e: Exception) {
            runCatching { contentResolver.delete(uri,null,null) }
            throw e
        }
    }

    override fun onDestroy() {
        finishCapture()
        super.onDestroy()
    }
}
