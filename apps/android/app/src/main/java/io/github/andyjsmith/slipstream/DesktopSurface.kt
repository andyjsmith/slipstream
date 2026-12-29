package io.github.andyjsmith.slipstream

import android.annotation.SuppressLint
import android.content.Context
import android.text.InputType
import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.PointerIcon
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager
import kotlin.math.roundToInt

/** Shows the desktop, and takes fingers, mice, and keyboards. */
@SuppressLint("ViewConstructor")
class DesktopSurface(context: Context, private val desktop: Desktop) : SurfaceView(context), SurfaceHolder.Callback {
    init {
        holder.addCallback(this)
        isFocusable = true
        isFocusableInTouchMode = true
    }

    override fun surfaceCreated(holder: SurfaceHolder) {}
    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) = desktop.show(holder.surface, width, height)
    override fun surfaceDestroyed(holder: SurfaceHolder) = desktop.hide()

    override fun onAttachedToWindow() {
        super.onAttachedToWindow()
        requestFocus()
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus) desktop.shareClip() else desktop.releaseAll()
    }

    // Fingers and mice

    private fun isMouse(e: MotionEvent) = e.getToolType(0) == MotionEvent.TOOL_TYPE_MOUSE

    @SuppressLint("ClickableViewAccessibility")
    override fun onTouchEvent(e: MotionEvent): Boolean {
        requestFocus()
        if (isMouse(e)) {
            desktop.mouse(e.x, e.y)
            return true
        }
        val i = e.actionIndex
        when (e.actionMasked) {
            MotionEvent.ACTION_DOWN, MotionEvent.ACTION_POINTER_DOWN -> {
                // Not only once for each picture of the display.
                requestUnbufferedDispatch(e)
                desktop.touch(0, e.getPointerId(i), e.getX(i), e.getY(i))
            }
            MotionEvent.ACTION_MOVE -> for (p in 0 until e.pointerCount) desktop.touch(1, e.getPointerId(p), e.getX(p), e.getY(p))
            MotionEvent.ACTION_UP, MotionEvent.ACTION_POINTER_UP -> desktop.touch(2, e.getPointerId(i), e.getX(i), e.getY(i))
            MotionEvent.ACTION_CANCEL -> for (p in 0 until e.pointerCount) desktop.touch(3, e.getPointerId(p), e.getX(p), e.getY(p))
        }
        return true
    }

    override fun onGenericMotionEvent(e: MotionEvent): Boolean {
        if (!e.isFromSource(InputDevice.SOURCE_CLASS_POINTER)) return super.onGenericMotionEvent(e)
        when (e.actionMasked) {
            MotionEvent.ACTION_HOVER_MOVE -> desktop.mouse(e.x, e.y)
            MotionEvent.ACTION_BUTTON_PRESS, MotionEvent.ACTION_BUTTON_RELEASE -> {
                val button = when (e.actionButton) {
                    MotionEvent.BUTTON_PRIMARY -> 0
                    MotionEvent.BUTTON_SECONDARY, MotionEvent.BUTTON_STYLUS_PRIMARY -> 1
                    MotionEvent.BUTTON_TERTIARY -> 2
                    MotionEvent.BUTTON_BACK -> 3
                    MotionEvent.BUTTON_FORWARD -> 4
                    else -> return false
                }
                desktop.mouse(e.x, e.y)
                desktop.button(button, e.actionMasked == MotionEvent.ACTION_BUTTON_PRESS)
            }
            MotionEvent.ACTION_SCROLL -> desktop.wheel(
                (e.getAxisValue(MotionEvent.AXIS_HSCROLL) * 120).roundToInt(), (-e.getAxisValue(MotionEvent.AXIS_VSCROLL) * 120).roundToInt(),
            )
            else -> return super.onGenericMotionEvent(e)
        }
        return true
    }

    /** The desktop's own pointer is drawn instead. */
    override fun onResolvePointerIcon(e: MotionEvent, pointerIndex: Int): PointerIcon = PointerIcon.getSystemIcon(context, PointerIcon.TYPE_NULL)

    // Keyboards

    /** Real keyboards tell a key's place as Linux numbers it, which is what hosts want. */
    private fun place(e: KeyEvent) = e.scanCode.takeIf { it in 1..0x2ff && e.deviceId > 0 && e.flags and KeyEvent.FLAG_SOFT_KEYBOARD == 0 }

    private fun stays(code: Int) = code == KeyEvent.KEYCODE_BACK || code == KeyEvent.KEYCODE_VOLUME_UP || code == KeyEvent.KEYCODE_VOLUME_DOWN || code == KeyEvent.KEYCODE_VOLUME_MUTE

    override fun onKeyDown(code: Int, e: KeyEvent): Boolean {
        if (stays(code)) return super.onKeyDown(code, e)
        val place = place(e)
        val key = OTHER_KEYS[code]
        when {
            place != null -> desktop.key(place, true)
            key != null -> desktop.tap(key)
            e.unicodeChar != 0 -> desktop.type(String(Character.toChars(e.unicodeChar and 0x7fffffff)))
            else -> return super.onKeyDown(code, e)
        }
        return true
    }

    override fun onKeyUp(code: Int, e: KeyEvent): Boolean {
        if (stays(code)) return super.onKeyUp(code, e)
        place(e)?.let { desktop.key(it, false) }
        return true
    }

    override fun onCheckIsTextEditor() = true

    override fun onCreateInputConnection(about: EditorInfo): InputConnection {
        // Suggestions would have to know what is already there, and only the desktop knows that.
        about.inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
        about.imeOptions = EditorInfo.IME_FLAG_NO_FULLSCREEN or EditorInfo.IME_FLAG_NO_EXTRACT_UI or EditorInfo.IME_ACTION_NONE
        return Typing()
    }

    /** Some keyboards compose words all the same, and correct what they have typed already. */
    private inner class Typing : BaseInputConnection(this@DesktopSurface, false) {
        private var word = ""

        private fun become(text: String) {
            val same = word.commonPrefixWith(text).length
            repeat(word.length - same) { desktop.tap(BACKSPACE) }
            desktop.type(text.substring(same))
        }

        override fun setComposingText(text: CharSequence, cursor: Int): Boolean {
            become(text.toString())
            word = text.toString()
            return true
        }

        override fun commitText(text: CharSequence, cursor: Int): Boolean {
            become(text.toString())
            word = ""
            return true
        }

        override fun finishComposingText(): Boolean {
            word = ""
            return true
        }

        override fun deleteSurroundingText(before: Int, after: Int): Boolean {
            repeat(before) { desktop.tap(BACKSPACE) }
            repeat(after) { desktop.tap(DELETE) }
            return true
        }
    }

    fun showKeyboard(on: Boolean) {
        val m = context.getSystemService(InputMethodManager::class.java)
        if (on) {
            requestFocus()
            m.showSoftInput(this, 0)
        } else {
            m.hideSoftInputFromWindow(windowToken, 0)
        }
    }

    companion object {
        const val BACKSPACE = 14
        const val DELETE = 111

        private val OTHER_KEYS = mapOf(
            KeyEvent.KEYCODE_DEL to BACKSPACE, KeyEvent.KEYCODE_FORWARD_DEL to DELETE, KeyEvent.KEYCODE_ENTER to 28, KeyEvent.KEYCODE_NUMPAD_ENTER to 96,
            KeyEvent.KEYCODE_TAB to 15, KeyEvent.KEYCODE_ESCAPE to 1, KeyEvent.KEYCODE_DPAD_UP to 103, KeyEvent.KEYCODE_DPAD_DOWN to 108,
            KeyEvent.KEYCODE_DPAD_LEFT to 105, KeyEvent.KEYCODE_DPAD_RIGHT to 106, KeyEvent.KEYCODE_MOVE_HOME to 102, KeyEvent.KEYCODE_MOVE_END to 107,
            KeyEvent.KEYCODE_PAGE_UP to 104, KeyEvent.KEYCODE_PAGE_DOWN to 109, KeyEvent.KEYCODE_INSERT to 110,
        )
    }
}
