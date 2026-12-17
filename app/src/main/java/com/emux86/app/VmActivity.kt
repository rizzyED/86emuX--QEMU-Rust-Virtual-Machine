package com.emux86.app

import android.app.Activity
import android.content.Intent
import android.content.res.Configuration
import android.os.Bundle
import android.view.Display
import android.view.Gravity
import android.view.InputDevice
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.WindowInsets
import android.view.WindowInsetsController
import android.view.WindowManager
import android.view.inputmethod.InputMethodManager
import android.widget.Button
import android.widget.FrameLayout
import android.widget.HorizontalScrollView
import android.widget.PopupMenu
import android.widget.ProgressBar
import android.widget.Toast

/** Full-screen view of the running VM. */
class VmActivity : Activity() {
    companion object {
        const val ID = "id"
        const val NAME = "name"
        private const val EMERGENCY_MS = 10_000L
        private const val RESIZE_DELAY_MS = 400L

        private val KEYS = listOf(
            "Esc" to KeyEvent.KEYCODE_ESCAPE, "Tab" to KeyEvent.KEYCODE_TAB,
            "Ctrl" to KeyEvent.KEYCODE_CTRL_LEFT, "Alt" to KeyEvent.KEYCODE_ALT_LEFT,
            "Shift" to KeyEvent.KEYCODE_SHIFT_LEFT, "Win" to KeyEvent.KEYCODE_META_LEFT,
            "←" to KeyEvent.KEYCODE_DPAD_LEFT, "↑" to KeyEvent.KEYCODE_DPAD_UP,
            "↓" to KeyEvent.KEYCODE_DPAD_DOWN, "→" to KeyEvent.KEYCODE_DPAD_RIGHT,
            "Del" to KeyEvent.KEYCODE_FORWARD_DEL, "Home" to KeyEvent.KEYCODE_MOVE_HOME,
            "End" to KeyEvent.KEYCODE_MOVE_END, "PgUp" to KeyEvent.KEYCODE_PAGE_UP,
            "PgDn" to KeyEvent.KEYCODE_PAGE_DOWN,
        ) + (1..12).map { "F$it" to KeyEvent.KEYCODE_F1 + it - 1 }
        private val MODIFIERS = setOf(
            KeyEvent.KEYCODE_CTRL_LEFT, KeyEvent.KEYCODE_ALT_LEFT,
            KeyEvent.KEYCODE_SHIFT_LEFT, KeyEvent.KEYCODE_META_LEFT,
        )

        /** Left for Android to handle. */
        private val PHONE_KEYS = setOf(
            KeyEvent.KEYCODE_UNKNOWN, KeyEvent.KEYCODE_HOME, KeyEvent.KEYCODE_APP_SWITCH, KeyEvent.KEYCODE_POWER,
            KeyEvent.KEYCODE_VOLUME_MUTE, KeyEvent.KEYCODE_MUTE, KeyEvent.KEYCODE_HEADSETHOOK,
            KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE, KeyEvent.KEYCODE_MEDIA_NEXT, KeyEvent.KEYCODE_MEDIA_PREVIOUS,
        )
        private val SPOKEN = mapOf("←" to "Left arrow", "↑" to "Up arrow", "↓" to "Down arrow", "→" to "Right arrow")
    }

    private lateinit var focus: FocusMode
    private lateinit var root: FrameLayout
    private lateinit var stage: FrameLayout
    private lateinit var keyBar: View
    private lateinit var id: String
    private var name = ""
    private var screen: ScreenView? = null
    private var vm = 0L
    private var starting = false
    private var paused = false
    private val held = mutableMapOf<Int, Button>()
    private val stateChanged = { show(Running.state) }

    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        id = intent.getStringExtra(ID) ?: return finish()
        name = intent.getStringExtra(NAME).orEmpty()
        focus = FocusMode(this)
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        window.setDecorFitsSystemWindows(false)

        stage = FrameLayout(this).apply {
            addView(ProgressBar(context), FrameLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT, Gravity.CENTER))
        }
        keyBar = keyBar().apply { visibility = View.GONE }
        val column = column(this, stage, keyBar)
        (stage.layoutParams as android.widget.LinearLayout.LayoutParams).apply { height = 0; weight = 1f }
        root = FrameLayout(this).apply {
            addView(column, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))
            val menu = button(context, "Menu", Look.QUIET) { menu(it) }.apply { alpha = 0.75f }
            addView(menu, FrameLayout.LayoutParams(WRAP_CONTENT, dp(48), Gravity.TOP or Gravity.END).apply { setMargins(dp(8), dp(8), dp(8), dp(8)) })
            // Only the on-screen keyboard shrinks the picture; it must not change the guest's resolution.
            setOnApplyWindowInsetsListener { _, insets ->
                column.setPadding(0, 0, 0, insets.getInsets(WindowInsets.Type.ime()).bottom)
                insets
            }
            addOnLayoutChangeListener { _, l, t, r, b, ol, ot, or, ob -> if (r - l != or - ol || b - t != ob - ot) resizeSoon() }
        }
        setContentView(root)
        hideBars()

        // Starting needs the real window size, so wait for the first layout.
        root.post {
            if (Running.state is Running.On || Running.state is Running.Starting) return@post
            // Android restored this screen after the VM was gone; don't boot it unasked.
            if (state != null) return@post finish()
            val (w, h) = guestSize()
            starting = true
            VmService.start(this, id, name, w, h)
        }
    }

    override fun onStart() {
        super.onStart()
        if (!::root.isInitialized) return
        Running.listeners += stateChanged
        // An earlier run's ending isn't ours; only react if we saw this one start.
        if (Running.state !is Running.Ended || vm != 0L || starting) show(Running.state)
    }

    override fun onStop() {
        Running.listeners -= stateChanged
        super.onStop()
    }

    override fun onResume() {
        super.onResume()
        if (::focus.isInitialized) focus.resume()
    }

    override fun onDestroy() {
        screen?.close()
        mainThread.removeCallbacks(resize)
        mainThread.removeCallbacks(emergency)
        super.onDestroy()
    }

    private fun show(state: Running.State) {
        when (state) {
            is Running.On -> if (state.id != id) finish() else if (vm != state.vm) attach(state.vm)
            is Running.Ended -> if (state.id == id) {
                focus.leave()
                val problem = state.problem
                if (problem == null) finish() else alert(problem, "$name stopped") { finish() }
            }
            else -> Unit
        }
    }

    private fun attach(running: Long) {
        vm = running
        screen = ScreenView(this, running).also {
            stage.removeAllViews()
            stage.addView(it, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT, Gravity.CENTER))
            it.afterText = { releaseModifiers() }
            it.requestFocus()
        }
        resizeSoon()
    }

    /** Runs a command for the VM off the main thread. */
    private fun command(action: (Long) -> Unit) {
        val target = vm
        if (target == 0L) return
        Thread {
            runCatching { action(target) }.onFailure { e -> mainThread.post { if (!isDestroyed) toast(e.message ?: "That didn't work.") } }
        }.start()
    }

    private fun toast(text: String) = Toast.makeText(this, text, Toast.LENGTH_LONG).show()

    // Screen size

    /** scrcpy names the display it creates after itself; any second display is treated the same way. */
    private fun onScrcpy() = display.let { it != null && (it.displayId != Display.DEFAULT_DISPLAY || it.name.contains("scrcpy", true)) }

    /**
     * Phone screens have far more pixels than a guest can draw quickly, so they
     * get 720 lines. A scrcpy window on a computer gets its real size, up to 1080.
     */
    private fun guestSize(): Pair<Int, Int> {
        val w = root.width.coerceAtLeast(1)
        val h = root.height.coerceAtLeast(1)
        val limit = if (onScrcpy()) 1080 else 720
        val shrink = minOf(1f, limit.toFloat() / minOf(w, h))
        return (w * shrink).toInt() to (h * shrink).toInt()
    }

    private var lastRequest: Pair<Int, Int>? = null
    private val resize = Runnable {
        val size = guestSize()
        if (vm != 0L && size != lastRequest) {
            lastRequest = size
            // False means the guest has no driver for this; the picture is scaled instead.
            command { Native.requestSize(it, size.first, size.second) }
        }
    }

    private fun resizeSoon() {
        mainThread.removeCallbacks(resize)
        mainThread.postDelayed(resize, RESIZE_DELAY_MS)
    }

    override fun onConfigurationChanged(config: Configuration) {
        super.onConfigurationChanged(config)
        resizeSoon()
    }
    
    override fun onMovedToDisplay(displayId: Int, config: Configuration) {
        super.onMovedToDisplay(displayId, config)
        resizeSoon()
    }
    private fun hideBars() = window.insetsController?.run {
        systemBarsBehavior = WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        hide(WindowInsets.Type.systemBars())
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus && ::root.isInitialized) hideBars()
    }

    // Keys

    private fun keyBar(): View {
        val keys = row(this)
        for ((text, code) in KEYS) {
            val b = button(this, text, Look.QUIET) { pressBarKey(code, it as Button) }
            b.setPadding(dp(14), 0, dp(14), 0)
            b.contentDescription = SPOKEN[text]
            keys.addView(b)
        }
        return HorizontalScrollView(this).apply {
            setBackgroundColor(getColor(R.color.bg))
            isHorizontalScrollBarEnabled = false
            addView(keys)
        }
    }

    /** Ctrl, Alt, Shift and Win stay down until the next key, so shortcuts work one-handed. */
    private fun pressBarKey(code: Int, button: Button) {
        val s = screen ?: return
        if (code !in MODIFIERS) {
            s.tapKey(code)
            releaseModifiers()
        } else if (held.remove(code) != null) {
            s.key(code, false)
            button.isSelected = false
            button.background = ripple(this, R.color.surface, 24)
        } else {
            s.key(code, true)
            held[code] = button
            button.isSelected = true
            button.background = ripple(this, R.color.line, 24)
        }
    }

    private fun releaseModifiers() = held.toMap().forEach { (code, button) -> pressBarKey(code, button) }

    private val volumeDown = mutableSetOf<Int>()
    private val emergency = Runnable {
        if (focus.on) {
            toast("Focus mode ended. Turning the VM off.")
            command(Native::kill)
        }
    }

    override fun dispatchKeyEvent(e: KeyEvent): Boolean {
        val down = e.action == KeyEvent.ACTION_DOWN
        when (e.keyCode) {
            KeyEvent.KEYCODE_VOLUME_UP, KeyEvent.KEYCODE_VOLUME_DOWN -> {
                // Holding both volume keys is the way out of focus mode if the guest hangs.
                if (down) volumeDown += e.keyCode else volumeDown -= e.keyCode
                if (volumeDown.size < 2) mainThread.removeCallbacks(emergency)
                else if (e.repeatCount == 0) mainThread.postDelayed(emergency, EMERGENCY_MS)
                return super.dispatchKeyEvent(e)
            }
            KeyEvent.KEYCODE_BACK -> {
                // A mouse's right button also sends Back.
                if (e.isFromSource(InputDevice.SOURCE_MOUSE)) return true
                if (focus.on) {
                    if (down && e.repeatCount == 0) toast("Focus mode is on until the VM is shut down.")
                    return true
                }
                return super.dispatchKeyEvent(e)
            }
        }
        val s = screen
        if (s == null || !s.hasFocus() || e.keyCode in PHONE_KEYS) return super.dispatchKeyEvent(e)
        s.key(e.keyCode, down)
        return true
    }

    // Menu

    private fun menu(anchor: View) = PopupMenu(this, anchor).run {
        fun item(text: String, action: () -> Unit) = menu.add(text).setOnMenuItemClickListener { action(); true }
        val s = screen
        if (s != null) {
            item("Keyboard") { s.requestFocus(); getSystemService(InputMethodManager::class.java).showSoftInput(s, 0) }
            item(if (keyBar.visibility == View.VISIBLE) "Hide extra keys" else "Show extra keys") {
                keyBar.visibility = if (keyBar.visibility == View.VISIBLE) View.GONE else View.VISIBLE
            }
            item(if (s.trackpad) "Touch: click where I tap" else "Touch: use as trackpad") { s.trackpad = !s.trackpad }
            if (!focus.on) item("Turn on focus mode") { offerFocus() }
            item(if (paused) "Resume" else "Pause") {
                val pause = !paused
                paused = pause
                command { Native.setPaused(it, pause) }
            }
            item("Press power button") { command(Native::powerButton) }
            item("Restart") { confirm("Restart $name?", "Unsaved work inside it will be lost.", "Restart") { command(Native::reset) } }
            item("Force off") { confirm("Force $name off?", "This is like pulling the plug. Unsaved work will be lost.", "Force off") { command(Native::kill) } }
        }
        if (!focus.on) item("Back to list (keeps running)") { finish() }
        show()
    }

    private fun offerFocus() {
        val lock = if (focus.strict) "Home, Recents and notifications will be blocked."
        else "Android will ask to pin this app. Pinning can still be undone with the system gesture."
        confirm(
            "Turn on focus mode?",
            "You'll stay in $name until it shuts down or the phone turns off. $lock\n\n" +
                "If the VM hangs, hold both volume buttons for 10 seconds to force it off.",
            "Turn on",
        ) { focus.enter() }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        if (intent.getStringExtra(ID) != id) toast("Shut down $name first.")
    }
}
