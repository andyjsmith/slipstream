package io.github.andyjsmith.slipstream

import android.Manifest
import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.ContentValues
import android.content.Context
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.media.MediaScannerConnection
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.os.Handler
import android.os.Looper
import android.os.VibrationEffect
import android.os.Vibrator
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.view.Surface
import android.webkit.MimeTypeMap
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.content.ContextCompat
import androidx.core.content.FileProvider
import java.io.ByteArrayOutputStream
import java.io.File
import java.util.concurrent.Executors

/** What has to be answered before it goes on. */
sealed interface Question {
    data class Trust(val fingerprint: String, val changed: Boolean) : Question
    data class Login(val wrong: String?) : Question
    /** Somebody ended this on purpose. */
    data class Again(val why: String) : Question
    data class Over(val why: String) : Question
}

data class Moving(val id: Long, val name: String, val sending: Boolean, val percent: Int)

/** Something to read once, and maybe to do about it. */
class Notice(val text: String, val action: String? = null, val act: () -> Unit = {})

/** A connection and what is known about it. Everything here is for the main thread. */
class Desktop(private val context: Context, private val store: Store, val computer: Computer, shape: Shape, density: Float) : Core.Listener {
    private val main = Handler(Looper.getMainLooper())
    private val work = Executors.newSingleThreadExecutor()
    private val clipboard = context.getSystemService(ClipboardManager::class.java)
    private var session = 0L
    private var attached: Surface? = null

    var status by mutableStateOf("Connecting…")
        private set
    /** Pictures come. */
    var live by mutableStateOf(false)
        private set
    var question by mutableStateOf<Question?>(null)
        private set
    var moving by mutableStateOf<Moving?>(null)
        private set
    var notice by mutableStateOf<Notice?>(null)
    var takesMicrophone by mutableStateOf(false)
        private set
    var microphone by mutableStateOf(false)
        private set
    var takesFiles by mutableStateOf(false)
        private set
    var touchpad by mutableStateOf(store.prefs.touchpad)
        private set
    /** A place in [Fit]. */
    var fit by mutableIntStateOf(store.computers.firstOrNull { it.id == computer.id }?.fit ?: store.prefs.fit)
        private set
    /** Bits of the keys that wait for the next one. */
    var modifiers by mutableIntStateOf(0)
        private set
    private var takesImages = false
    private var connected = false
    private var offered: Pair<String, String>? = null
    /** When the clip that was handled last was copied. */
    private var clipSeen = 0L
    /** Files that were chosen while there was no connection. */
    private var unsent = emptyList<String>()

    init {
        val p = store.prefs
        val password = store.password(computer.id).orEmpty()
        session = Core.start(
            this, computer.address, computer.user, password, shape.width, shape.height, shape.scale, density,
            p.touchpad, p.clipboard, p.fps, p.quality, p.mbps, p.mode, p.sound, fit,
        )
        if (session == 0L) question = Question.Over("Something went wrong inside the app.")
    }

    override fun onNews(kind: Int, flag: Boolean, number: Long, text: String, detail: String, data: ByteArray) {
        main.post { if (session != 0L) news(kind, flag, number, text, detail, data) }
    }

    private fun news(kind: Int, flag: Boolean, number: Long, text: String, detail: String, data: ByteArray) {
        when (kind) {
            Core.STATUS -> status = text
            Core.TRUST -> question = Question.Trust(text, flag)
            Core.LOGIN -> question = Question.Login(text.ifEmpty { null })
            Core.CONNECTED -> {
                question = null
                if (!connected) Connected.start(context, computer.title)
                connected = true
                live = true
                offered?.let { (user, password) ->
                    if (store.computers.any { it.id == computer.id }) {
                        store.put(computer.copy(user = user, fit = store.computers.first { it.id == computer.id }.fit))
                        store.setPassword(computer.id, password.ifEmpty { null })
                    }
                }
                offered = null
                if (store.computers.any { it.id == computer.id }) store.used(store.computers.first { it.id == computer.id })
                shareClip()
            }
            Core.LOST -> {
                live = false
                status = "The connection was lost. Trying again…"
            }
            Core.ASK -> {
                live = false
                question = Question.Again(text)
            }
            Core.ENDED -> {
                live = false
                question = Question.Over(text)
            }
            Core.CLIPBOARD -> setClip(ClipData.newPlainText("Slipstream", text))
            Core.ACCEPTS -> {
                takesMicrophone = flag
                takesImages = number and 1 != 0L
                takesFiles = number and 4 != 0L
                if (takesFiles && unsent.isNotEmpty()) Core.sendFiles(session, unsent.toTypedArray())
                unsent = emptyList()
                shareClip()
            }
            Core.NOTICE -> notice = Notice(text)
            Core.COPIED_IMAGE -> work.execute {
                runCatching {
                    val folder = File(context.cacheDir, "images").apply { deleteRecursively(); mkdirs() }
                    val file = File(folder, "${System.currentTimeMillis()}.png").apply { writeBytes(data) }
                    val uri = FileProvider.getUriForFile(context, "io.github.andyjsmith.slipstream.files", file)
                    main.post { setClip(ClipData.newUri(context.contentResolver, "Slipstream", uri)) }
                }
            }
            Core.COPIED_FILES -> {
                val files = text.lines().map(::File)
                val what = if (files.size == 1) files[0].name else "${files.size} files"
                notice = Notice("Copied there: $what", "Save") { save(files) }
            }
            Core.TRANSFER -> moving = Moving(number, text, flag, detail.toIntOrNull() ?: 0)
            Core.TRANSFER_ENDED -> {
                moving = null
                if (detail.isNotEmpty()) notice = Notice("$text: $detail") else if (flag) notice = Notice("Sent: $text")
            }
            Core.BUZZ -> context.getSystemService(Vibrator::class.java)?.takeIf { it.hasVibrator() }?.vibrate(if (Build.VERSION.SDK_INT >= 29) VibrationEffect.createPredefined(VibrationEffect.EFFECT_CLICK) else VibrationEffect.createOneShot(20, VibrationEffect.DEFAULT_AMPLITUDE))
        }
    }

    fun trust() {
        question = null
        Core.trust(session)
    }

    fun login(user: String, password: String, save: Boolean) {
        question = null
        offered = if (save) user to password else null
        Core.login(session, user, password)
    }

    fun again() {
        question = null
        status = "Connecting…"
        Core.again(session)
    }

    /** Ends it. Nothing here does anything after this. */
    fun close() {
        val s = session
        if (s == 0L) return
        if (attached != null) Core.surface(s, null, 0, 0)
        attached = null
        session = 0
        live = false
        Connected.stop(context)
        work.shutdown()
        Thread({ Core.stop(s) }, "stop").start()
    }

    fun show(surface: Surface, width: Int, height: Int) {
        if (attached === surface) Core.resize(session, width, height) else Core.surface(session, surface, width, height)
        if (session != 0L) attached = surface
    }

    fun hide() {
        if (attached != null) Core.surface(session, null, 0, 0)
        attached = null
    }

    fun covered(pixels: Float) = Core.covered(session, pixels)
    fun touch(phase: Int, id: Int, x: Float, y: Float) = Core.touch(session, phase, id, x, y)
    fun mouse(x: Float, y: Float) = Core.mouse(session, x, y)
    fun button(button: Int, pressed: Boolean) = Core.button(session, button, pressed)
    fun wheel(dx: Int, dy: Int) = Core.wheel(session, dx, dy)
    fun zoom() = Core.zoom(session)
    fun key(code: Int, pressed: Boolean) = Core.key(session, code, pressed)
    fun stats(): String = if (session == 0L) "" else Core.stats(session)
    fun cancel(id: Long) = Core.cancel(session, id)

    fun useTouchpad(on: Boolean) {
        touchpad = on
        store.change(store.prefs.copy(touchpad = on))
        Core.touchpad(session, on)
    }

    /** Remembered for this computer, if it is in the list. */
    fun useFit(to: Fit) {
        fit = to.ordinal
        store.computers.firstOrNull { it.id == computer.id }?.let { store.put(it.copy(fit = fit)) }
        val p = store.prefs
        Core.settings(session, p.fps, p.quality, p.mbps, p.mode, p.sound, fit)
    }

    fun useMicrophone(on: Boolean) {
        microphone = on
        Core.microphone(session, on)
    }

    fun modifier(which: Int) {
        if (session != 0L) modifiers = Core.modifier(session, which)
    }

    fun tap(code: Int) {
        Core.tap(session, code)
        modifiers = 0
    }

    fun type(text: String) {
        if (session == 0L || text.isEmpty()) return
        val left = Core.text(session, text)
        modifiers = 0
        if (left.isNotEmpty()) notice = Notice("There is no key for $left. Copy and paste it instead.")
    }

    fun releaseAll() {
        Core.releaseAll(session)
        modifiers = 0
    }

    // The clipboard

    private fun setClip(clip: ClipData) {
        // Apps in the background may not do this.
        runCatching {
            clipboard.setPrimaryClip(clip)
            clipSeen = clipboard.primaryClipDescription?.timestamp ?: clipSeen
        }
    }

    /** Sends what was copied here since the last time. The system tells people when an app looks, so it only looks at what is new. */
    fun shareClip() {
        if (!connected || !store.prefs.clipboard) return
        val about = clipboard.primaryClipDescription ?: return
        if (about.timestamp <= clipSeen) return
        val image = about.hasMimeType("image/*")
        // Whether there may be images is known a moment later.
        if (image && !takesImages) return
        if (!image && !about.hasMimeType(ClipDescription.MIMETYPE_TEXT_PLAIN) && !about.hasMimeType(ClipDescription.MIMETYPE_TEXT_HTML)) return
        clipSeen = about.timestamp
        val item = clipboard.primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0) ?: return
        val uri = item.uri
        if (image && uri != null) {
            work.execute {
                val png = runCatching { png(uri) }.getOrNull() ?: return@execute
                main.post { Core.copyImage(session, png) }
            }
        } else {
            item.coerceToText(context)?.toString()?.let { Core.copyText(session, it) }
        }
    }

    private fun png(uri: Uri): ByteArray? {
        val bytes = context.contentResolver.openInputStream(uri)?.use { it.readBytes() } ?: return null
        if (context.contentResolver.getType(uri) == "image/png") return bytes
        val picture = BitmapFactory.decodeByteArray(bytes, 0, bytes.size) ?: return null
        return ByteArrayOutputStream().also { picture.compress(Bitmap.CompressFormat.PNG, 100, it) }.toByteArray()
    }

    // Files

    /** Copies the chosen files into the app, since the other side of a [Uri] may be anything, and sends them from there. */
    fun send(uris: List<Uri>) {
        if (uris.isEmpty()) return
        work.execute {
            val folder = File(context.cacheDir, "sending/${System.nanoTime()}").apply { mkdirs() }
            File(context.cacheDir, "sending").listFiles()?.filter { it.lastModified() < System.currentTimeMillis() - 86_400_000 }?.forEach { it.deleteRecursively() }
            val files = uris.mapIndexedNotNull { i, uri ->
                runCatching {
                    val given = context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { if (it.moveToFirst()) it.getString(0) else null }
                    val name = (given ?: uri.lastPathSegment ?: "file").replace('/', '_').ifBlank { "file" }.let { if (it == "." || it == "..") "file" else it }
                    val file = File(folder, name).let { if (it.exists()) File(folder, "$i $name") else it }
                    context.contentResolver.openInputStream(uri)!!.use { from -> file.outputStream().use { from.copyTo(it) } }
                    file.path
                }.getOrNull()
            }
            main.post {
                if (files.size < uris.size) notice = Notice("Some files could not be read.")
                if (live) Core.sendFiles(session, files.toTypedArray()) else unsent = unsent + files
            }
        }
    }

    /** Files that wait for the permission to save them. Only Android 9 asks for one. */
    var unsaved by mutableStateOf<List<File>?>(null)
        private set

    private fun save(files: List<File>) {
        val may = Build.VERSION.SDK_INT >= 29 || ContextCompat.checkSelfPermission(context, Manifest.permission.WRITE_EXTERNAL_STORAGE) == PackageManager.PERMISSION_GRANTED
        if (may) store(files) else unsaved = files
    }

    /** The answer to [unsaved]. */
    fun maySave(yes: Boolean) {
        val files = unsaved ?: return
        unsaved = null
        if (yes) store(files) else notice = Notice("Without the permission for storage, files cannot be saved.")
    }

    /** Puts files into the device's downloads. */
    private fun store(files: List<File>) = work.execute {
        val all = files.flatMap { top -> top.walk().filter { it.isFile }.map { it to it.parentFile!!.relativeTo(top.parentFile!!).path } }
        val saved = all.count { (file, folder) ->
            runCatching {
                if (Build.VERSION.SDK_INT < 29) {
                    saveInFolder(file, folder)
                    return@runCatching
                }
                val about = ContentValues().apply {
                    put(MediaStore.MediaColumns.DISPLAY_NAME, file.name)
                    put(MediaStore.MediaColumns.MIME_TYPE, MimeTypeMap.getSingleton().getMimeTypeFromExtension(file.extension.lowercase()) ?: "application/octet-stream")
                    put(MediaStore.MediaColumns.RELATIVE_PATH, listOf("Download", folder).filter { it.isNotEmpty() }.joinToString("/"))
                }
                val uri = context.contentResolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, about)!!
                context.contentResolver.openOutputStream(uri)!!.use { to -> file.inputStream().use { it.copyTo(to) } }
            }.isSuccess
        }
        main.post { notice = Notice(if (saved == all.size) "Saved to the downloads" else "${all.size - saved} of ${all.size} files could not be saved.") }
    }

    /** For Android 9, where the downloads are a folder like any other. */
    @Suppress("DEPRECATION")
    private fun saveInFolder(file: File, folder: String) {
        val to = File(Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS), folder).apply { mkdirs() }
        val free = generateSequence(0) { it + 1 }.map { n -> if (n == 0) file.name else "${file.nameWithoutExtension} ($n)" + if (file.extension.isEmpty()) "" else ".${file.extension}" }
            .map { File(to, it) }.first { !it.exists() }
        file.copyTo(free)
        MediaScannerConnection.scanFile(context, arrayOf(free.path), null, null)
    }
}
