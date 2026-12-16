package com.emux86.app

import android.content.Context
import android.text.InputType
import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.ViewConfiguration
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import kotlin.math.abs

/** Shows the VM's screen and turns touch, mouse and keyboard into PC input. */
class ScreenView(context: Context, private val vm: Long) : SurfaceView(context), SurfaceHolder.Callback {
    /** True: the screen is a trackpad. False: touching a spot clicks it. */
    var trackpad = true

    private val input: ExecutorService = Executors.newSingleThreadExecutor()
    private var painter: Painter? = null
    private var guestW = 0
    private var guestH = 0

    init {
        isFocusable = true
        isFocusableInTouchMode = true
        contentDescription = "Virtual machine screen"
        holder.addCallback(this)
    }

    fun close() {
        painter?.finish()
        input.shutdown()
    }

    /** Input goes through one background thread so it stays in order and never blocks drawing. */
    private fun send(action: () -> Unit) {
        if (!input.isShutdown) input.execute { runCatching(action) }
    }

    // Drawing

    private inner class Painter(private val holder: SurfaceHolder) : Thread("screen") {
        @Volatile private var running = true

        override fun run() {
            var seen = -1L
            var size = -1L
            try {
                while (running) {
                    val now = Native.waitFrame(vm, seen, 100)
                    if (now < 0) return
                    if (now == seen) continue
                    val s = Native.frameSize(vm)
                    if (s != size) {
                        size = s
                        mainThread.post { setGuestSize((s shr 32).toInt(), s.toInt()) }
                    }
                    if (Native.render(vm, holder.surface)) seen = now else sleep(16)
                }
            } catch (e: Exception) {
                // The VM stopped; the service reports why.
            }
        }

        fun finish() {
            running = false
            join(1000)
        }
    }

    override fun surfaceCreated(h: SurfaceHolder) {
        painter = Painter(h).also { it.start() }
    }

    override fun surfaceChanged(h: SurfaceHolder, format: Int, width: Int, height: Int) = Unit

    override fun surfaceDestroyed(h: SurfaceHolder) {
        painter?.finish()
        painter = null
    }

    private fun setGuestSize(w: Int, h: Int) {
        if (guestW == 0) { x = w / 2f; y = h / 2f }
        guestW = w
        guestH = h
        requestLayout()
    }

    override fun onMeasure(widthSpec: Int, heightSpec: Int) {
        val w = MeasureSpec.getSize(widthSpec)
        val h = MeasureSpec.getSize(heightSpec)
        if (guestW == 0) return setMeasuredDimension(w, h)
        if (w.toLong() * guestH > h.toLong() * guestW) {
            setMeasuredDimension((h.toLong() * guestW / guestH).toInt(), h)
        } else {
            setMeasuredDimension(w, (w.toLong() * guestH / guestW).toInt())
        }
    }

    // Keyboard

    fun key(code: Int, down: Boolean) = send { Native.key(vm, code, down) }

    fun tapKey(code: Int) {
        key(code, true)
        key(code, false)
    }

    override fun onCheckIsTextEditor() = true

    override fun onCreateInputConnection(info: EditorInfo): InputConnection {
        // "Visible password" turns off suggestions, so letters arrive as they're typed.
        info.inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD or
            InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
        info.imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI or EditorInfo.IME_FLAG_NO_FULLSCREEN or EditorInfo.IME_ACTION_NONE
        return object : BaseInputConnection(this, false) {
            private var composing = ""

            private fun replace(text: String) {
                val keep = composing.commonPrefixWith(text).length
                repeat(composing.length - keep) { tapKey(KeyEvent.KEYCODE_DEL) }
                val fresh = text.substring(keep)
                if (fresh.isNotEmpty()) onText(fresh)
            }

            override fun commitText(text: CharSequence, cursor: Int): Boolean {
                replace(text.toString())
                composing = ""
                return true
            }

            override fun setComposingText(text: CharSequence, cursor: Int): Boolean {
                replace(text.toString())
                composing = text.toString()
                return true
            }

            override fun finishComposingText(): Boolean {
                composing = ""
                return true
            }

            override fun deleteSurroundingText(before: Int, after: Int): Boolean {
                repeat(before) { tapKey(KeyEvent.KEYCODE_DEL) }
                repeat(after) { tapKey(KeyEvent.KEYCODE_FORWARD_DEL) }
                return true
            }
        }
    }

    /** Runs after typed text, so that held Ctrl/Alt keys can be let go. */
    var afterText: () -> Unit = {}

    private fun onText(text: String) {
        send { Native.typeText(vm, text) }
        afterText()
    }

    // Mouse and touch

    private var x = 0f
    private var y = 0f
    private var buttons = 0

    private fun point(newButtons: Int = buttons) {
        buttons = newButtons
        val px = x.toInt()
        val py = y.toInt()
        send { Native.pointer(vm, px, py, newButtons) }
    }

    private fun click(button: Int) {
        point(button)
        // Some systems miss a press and release that arrive together.
        send { Thread.sleep(40) }
        point(0)
    }

    private fun scroll(up: Boolean) {
        point(buttons or if (up) 8 else 16)
        point(buttons and 7)
    }

    private fun moveTo(nx: Float, ny: Float) {
        x = nx.coerceIn(0f, (guestW - 1).coerceAtLeast(0).toFloat())
        y = ny.coerceIn(0f, (guestH - 1).coerceAtLeast(0).toFloat())
    }

    private fun scale() = if (width == 0) 1f else guestW.toFloat() / width

    private val slop = ViewConfiguration.get(context).scaledTouchSlop
    private var lastX = 0f
    private var lastY = 0f
    private var startX = 0f
    private var startY = 0f
    private var fingers = 0
    private var moved = false
    private var dragging = false
    private var lastTap = 0L
    private var scrolled = 0f

    override fun onTouchEvent(e: MotionEvent): Boolean {
        requestFocus()
        when {
            e.isFromSource(InputDevice.SOURCE_MOUSE) -> mouse(e)
            trackpad -> trackpad(e)
            else -> direct(e)
        }
        return true
    }

    override fun onGenericMotionEvent(e: MotionEvent): Boolean {
        if (!e.isFromSource(InputDevice.SOURCE_CLASS_POINTER)) return super.onGenericMotionEvent(e)
        if (e.actionMasked == MotionEvent.ACTION_SCROLL) {
            val v = e.getAxisValue(MotionEvent.AXIS_VSCROLL)
            if (v != 0f) scroll(v > 0)
        } else {
            mouse(e)
        }
        return true
    }

    private fun mouse(e: MotionEvent) {
        moveTo(e.x * scale(), e.y * scale())
        val b = e.buttonState
        point(
            (if (b and MotionEvent.BUTTON_PRIMARY != 0) 1 else 0) or
                (if (b and MotionEvent.BUTTON_TERTIARY != 0) 2 else 0) or
                (if (b and MotionEvent.BUTTON_SECONDARY != 0) 4 else 0)
        )
    }

    private fun direct(e: MotionEvent) {
        moveTo(e.x * scale(), e.y * scale())
        when (e.actionMasked) {
            MotionEvent.ACTION_DOWN -> { point(0); point(1) }
            MotionEvent.ACTION_MOVE -> point()
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> point(0)
        }
    }

    /** One finger moves, tap clicks, two-finger tap right-clicks, two fingers scroll, tap-then-hold drags. */
    private fun trackpad(e: MotionEvent) {
        when (e.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                startX = e.x; startY = e.y
                lastX = e.x; lastY = e.y
                fingers = 1
                moved = false
                scrolled = 0f
                dragging = e.eventTime - lastTap < ViewConfiguration.getDoubleTapTimeout()
                if (dragging) point(1)
            }
            MotionEvent.ACTION_POINTER_DOWN -> {
                fingers = maxOf(fingers, e.pointerCount)
                lastX = e.x; lastY = e.y
            }
            MotionEvent.ACTION_POINTER_UP -> {
                // Follow whichever finger stays down, without a jump.
                val stays = if (e.actionIndex == 0) 1 else 0
                lastX = e.getX(stays); lastY = e.getY(stays)
            }
            MotionEvent.ACTION_MOVE -> {
                if (!moved && abs(e.x - startX) < slop && abs(e.y - startY) < slop) return
                moved = true
                val dx = e.x - lastX
                val dy = e.y - lastY
                lastX = e.x; lastY = e.y
                if (fingers >= 2) {
                    scrolled += dy
                    val step = slop * 2f
                    while (abs(scrolled) >= step) {
                        scroll(scrolled > 0)
                        scrolled -= if (scrolled > 0) step else -step
                    }
                } else {
                    moveTo(x + dx * scale() * 1.3f, y + dy * scale() * 1.3f)
                    point()
                }
            }
            MotionEvent.ACTION_UP -> {
                if (dragging) {
                    point(0)
                    lastTap = 0
                } else if (!moved && e.eventTime - e.downTime < ViewConfiguration.getLongPressTimeout()) {
                    click(if (fingers >= 2) 4 else 1)
                    if (fingers == 1) lastTap = e.eventTime
                }
                dragging = false
            }
            MotionEvent.ACTION_CANCEL -> {
                if (dragging) point(0)
                dragging = false
            }
        }
    }
}
