package com.emux86.app

import android.app.Activity
import android.content.Context
import android.content.res.ColorStateList
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.os.Handler
import android.os.Looper
import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.WindowInsets
import android.widget.Button
import android.widget.LinearLayout
import android.widget.TextView
import java.util.concurrent.Executors

/** Small set of helpers the screens are built from. */

private val worker = Executors.newSingleThreadExecutor()
val mainThread = Handler(Looper.getMainLooper())

/** Runs [work] in the background, then [done] or [failed] on screen if it's still there. */
fun <T> Activity.load(failed: (String) -> Unit, work: () -> T, done: (T) -> Unit) {
    worker.execute {
        val result = runCatching(work)
        mainThread.post {
            if (!isDestroyed) result.fold(done) { failed(it.message ?: "Something went wrong.") }
        }
    }
}

fun Context.dp(v: Int) = (v * resources.displayMetrics.density + 0.5f).toInt()

fun column(c: Context, vararg children: View) = LinearLayout(c).apply {
    orientation = LinearLayout.VERTICAL
    children.forEach { addView(it, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT)) }
}

fun label(c: Context, text: String, size: Float = 16f, color: Int = R.color.text, bold: Boolean = false) =
    TextView(c).apply {
        this.text = text
        textSize = size
        setTextColor(c.getColor(color))
        if (bold) typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
    }

enum class Look { FILLED, QUIET }

fun button(c: Context, text: String, look: Look, click: (View) -> Unit) = Button(c).apply {
    this.text = text
    isAllCaps = false
    textSize = 15f
    minHeight = c.dp(48)
    minimumHeight = c.dp(48)
    minWidth = c.dp(48)
    minimumWidth = c.dp(48)
    setPadding(c.dp(20), 0, c.dp(20), 0)
    stateListAnimator = null
    val filled = look == Look.FILLED
    setTextColor(c.getColor(if (filled) R.color.on_accent else R.color.accent))
    background = ripple(c, if (filled) R.color.accent else R.color.surface, 24)
    setOnClickListener(click)
}

fun ripple(c: Context, fill: Int, radius: Int) =
    RippleDrawable(ColorStateList.valueOf(c.getColor(R.color.line)), rounded(c, fill, radius), null)

fun rounded(c: Context, fill: Int, radius: Int) = GradientDrawable().apply {
    setColor(c.getColor(fill))
    cornerRadius = c.dp(radius).toFloat()
}

fun View.margins(left: Int = 0, top: Int = 0, right: Int = 0, bottom: Int = 0) = apply {
    val p = layoutParams as? LinearLayout.LayoutParams ?: LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT)
    p.setMargins(context.dp(left), context.dp(top), context.dp(right), context.dp(bottom))
    layoutParams = p
}

/** Keeps content clear of system bars, cutouts and the on-screen keyboard. */
fun Activity.showInset(content: View) {
    content.setOnApplyWindowInsetsListener { v, insets ->
        val i = insets.getInsets(
            WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout() or WindowInsets.Type.ime()
        )
        v.setPadding(i.left, i.top, i.right, i.bottom)
        WindowInsets.CONSUMED
    }
    setContentView(content)
    val night = resources.configuration.uiMode and 0x30 == 0x20
    val lightBars = 0x8 or 0x10 // APPEARANCE_LIGHT_STATUS_BARS | APPEARANCE_LIGHT_NAVIGATION_BARS
    window.insetsController?.setSystemBarsAppearance(if (night) 0 else lightBars, lightBars)
}

fun Activity.alert(message: String, title: String? = null, then: () -> Unit = {}) {
    if (isFinishing) return
    android.app.AlertDialog.Builder(this).setTitle(title).setMessage(message)
        .setPositiveButton("OK", null).setOnDismissListener { then() }.show()
}

fun Activity.confirm(title: String, message: String, action: String, yes: () -> Unit) {
    android.app.AlertDialog.Builder(this).setTitle(title).setMessage(message)
        .setPositiveButton(action) { _, _ -> yes() }.setNegativeButton("Cancel", null).show()
}

fun row(c: Context, vararg children: View) = LinearLayout(c).apply {
    gravity = Gravity.CENTER_VERTICAL
    children.forEach { addView(it) }
}

fun grow() = LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f)
