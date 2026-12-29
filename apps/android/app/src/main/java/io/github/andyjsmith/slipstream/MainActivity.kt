package io.github.andyjsmith.slipstream

import android.app.Application
import android.content.ClipboardManager
import android.content.Intent
import android.os.Build
import android.os.Bundle
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.viewModels
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.material3.dynamicLightColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import androidx.lifecycle.AndroidViewModel

/** Outlives the activity, and with it the connection. */
class Model(app: Application) : AndroidViewModel(app) {
    val store = Store(app)
    var desktop by mutableStateOf<Desktop?>(null)
        private set

    fun open(c: Computer, activity: MainActivity) {
        close()
        val (width, height) = activity.size()
        val density = activity.resources.displayMetrics.density
        val p = store.prefs
        desktop = Desktop(getApplication(), store, c, if (p.matchScreen) shapeFor(width, height, density, p.sizes) else null, density)
    }

    fun close() {
        desktop?.close()
        desktop = null
    }

    override fun onCleared() = close()
}

class MainActivity : ComponentActivity() {
    private val model: Model by viewModels()
    private val copied = ClipboardManager.OnPrimaryClipChangedListener { if (hasWindowFocus()) model.desktop?.shareClip() }

    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        enableEdgeToEdge()
        if (state == null) follow(intent)
        getSystemService(ClipboardManager::class.java).addPrimaryClipChangedListener(copied)
        setContent {
            Look {
                val desktop = model.desktop
                LaunchedEffect(desktop != null) { fullScreen(desktop != null) }
                if (desktop == null) Home(model.store) { model.open(it, this) } else DesktopScreen(desktop, model.store) { model.close() }
            }
        }
    }

    override fun onDestroy() {
        getSystemService(ClipboardManager::class.java).removePrimaryClipChangedListener(copied)
        super.onDestroy()
    }

    // A forgotten desktop does not keep the device awake for long. The connection comes back with the app.
    private val rest = Runnable { Connected.stop(this) }

    override fun onStop() {
        super.onStop()
        if (model.desktop != null) window.decorView.postDelayed(rest, 10 * 60_000)
    }

    override fun onStart() {
        super.onStart()
        window.decorView.removeCallbacks(rest)
        model.desktop?.takeIf { it.live }?.let { Connected.start(this, it.computer.title) }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        follow(intent)
    }

    /** Opens links such as slip://office. Only the address counts: a web page must not decide more. */
    private fun follow(intent: Intent) {
        val address = intent.takeIf { it.action == Intent.ACTION_VIEW }?.data?.takeIf { it.scheme == "slip" }?.schemeSpecificPart?.trim('/') ?: return
        if (address.isEmpty() || '@' in address) return
        val known = model.store.computers.find { it.address.removePrefix("slip://").trimEnd('/').equals(address, true) }
        model.open(known ?: Computer(address = address), this)
    }

    fun size(): Pair<Int, Int> = if (Build.VERSION.SDK_INT >= 30) {
        windowManager.currentWindowMetrics.bounds.let { it.width() to it.height() }
    } else {
        val m = android.util.DisplayMetrics()
        @Suppress("DEPRECATION") windowManager.defaultDisplay.getRealMetrics(m)
        m.widthPixels to m.heightPixels
    }

    private fun fullScreen(on: Boolean) {
        val bars = WindowCompat.getInsetsController(window, window.decorView)
        bars.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        if (on) bars.hide(WindowInsetsCompat.Type.systemBars()) else bars.show(WindowInsetsCompat.Type.systemBars())
        if (on) window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON) else window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        // Displays with more than 60 pictures a second often have to be asked.
        @Suppress("DEPRECATION") val display = if (Build.VERSION.SDK_INT >= 30) display else windowManager.defaultDisplay
        val now = display?.mode
        val best = display?.supportedModes?.filter { it.physicalWidth == now?.physicalWidth && it.physicalHeight == now.physicalHeight }?.maxByOrNull { it.refreshRate }
        window.attributes = window.attributes.apply { preferredDisplayModeId = if (on) best?.modeId ?: 0 else 0 }
    }
}

@Composable
fun Look(content: @Composable () -> Unit) {
    val dark = isSystemInDarkTheme()
    val context = LocalContext.current
    val colors = when {
        Build.VERSION.SDK_INT >= 31 -> if (dark) dynamicDarkColorScheme(context) else dynamicLightColorScheme(context)
        dark -> darkColorScheme(primary = Color(0xFF8AB4FF))
        else -> lightColorScheme(primary = Color(0xFF2F6BFF))
    }
    MaterialTheme(colorScheme = colors, content = content)
}
