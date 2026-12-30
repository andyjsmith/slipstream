package io.github.andyjsmith.slipstream

import android.content.Context
import android.view.Surface

/** The Rust part: connection, pictures, touch, and keys. See `crates/mobile`. A session is a number, and 0 is none. */
object Core {
    init {
        System.loadLibrary("slip_mobile")
    }

    /** Called on threads of the Rust part. */
    interface Listener {
        fun onNews(kind: Int, flag: Boolean, number: Long, text: String, detail: String, data: ByteArray)
    }

    const val STATUS = 1
    const val TRUST = 2
    const val LOGIN = 3
    const val CONNECTED = 4
    const val LOST = 5
    const val ASK = 6
    const val ENDED = 7
    const val CLIPBOARD = 8
    const val ACCEPTS = 9
    const val RECORDING = 10
    const val NOTICE = 11
    const val COPIED_IMAGE = 12
    const val COPIED_FILES = 13
    const val TRANSFER = 14
    const val TRANSFER_ENDED = 15
    const val BUZZ = 16
    const val FIRST_PICTURE = 17

    @JvmStatic external fun init(context: Context, files: String, cache: String)
    @JvmStatic external fun start(
        listener: Listener, address: String, user: String, password: String, width: Int, height: Int, scale: Int,
        density: Float, touchpad: Boolean, clipboard: Boolean, fps: Int, quality: Int, mbps: Int, mode: Int, sound: Boolean, fit: Int,
    ): Long
    /** Waits a moment, so not on the main thread. */
    @JvmStatic external fun stop(session: Long)
    @JvmStatic external fun trust(session: Long)
    @JvmStatic external fun login(session: Long, user: String, password: String)
    @JvmStatic external fun again(session: Long)
    @JvmStatic external fun surface(session: Long, surface: Surface?, width: Int, height: Int)
    @JvmStatic external fun resize(session: Long, width: Int, height: Int)
    /** Something covers this many pixels from below. */
    @JvmStatic external fun covered(session: Long, pixels: Float)
    @JvmStatic external fun touchpad(session: Long, on: Boolean)
    @JvmStatic external fun zoom(session: Long)
    /** Phases: 0 down, 1 move, 2 up, 3 canceled. */
    @JvmStatic external fun touch(session: Long, phase: Int, id: Int, x: Float, y: Float)
    @JvmStatic external fun mouse(session: Long, x: Float, y: Float)
    /** Left, right, middle, back, forward. */
    @JvmStatic external fun button(session: Long, button: Int, pressed: Boolean)
    @JvmStatic external fun wheel(session: Long, dx: Int, dy: Int)
    /** Keys have the numbers that Linux gives them. */
    @JvmStatic external fun key(session: Long, code: Int, pressed: Boolean)
    @JvmStatic external fun tap(session: Long, code: Int)
    /** Holds Ctrl, Alt, Shift, or the Windows key (0 to 3) for the next key, or no longer. Returns the bits of all that wait. */
    @JvmStatic external fun modifier(session: Long, which: Int): Int
    /** Returns the characters that cannot be typed. */
    @JvmStatic external fun text(session: Long, text: String): String
    @JvmStatic external fun releaseAll(session: Long)
    @JvmStatic external fun copyText(session: Long, text: String)
    @JvmStatic external fun copyImage(session: Long, png: ByteArray)
    @JvmStatic external fun sendFiles(session: Long, files: Array<String>)
    @JvmStatic external fun cancel(session: Long, transfer: Long)
    @JvmStatic external fun microphone(session: Long, on: Boolean)
    @JvmStatic external fun settings(session: Long, fps: Int, quality: Int, mbps: Int, mode: Int, sound: Boolean, fit: Int)
    @JvmStatic external fun screen(session: Long, width: Int, height: Int, scale: Int)
    @JvmStatic external fun stats(session: Long): String
    @JvmStatic external fun forget(address: String)
    @JvmStatic external fun hostOf(address: String): String
}
