package io.github.andyjsmith.slipstream

import android.Manifest
import android.content.pm.PackageManager
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.displayCutoutPadding
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.Logout
import androidx.compose.material.icons.filled.AspectRatio
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Keyboard
import androidx.compose.material.icons.filled.Mic
import androidx.compose.material.icons.filled.MicOff
import androidx.compose.material.icons.filled.MoreHoriz
import androidx.compose.material.icons.filled.Mouse
import androidx.compose.material.icons.filled.TouchApp
import androidx.compose.material.icons.filled.UploadFile
import androidx.compose.material.icons.filled.ZoomIn
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SnackbarResult
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.content.ContextCompat
import kotlinx.coroutines.delay
import kotlin.math.roundToInt

private val KEY_ROW = 48.dp

@Composable
fun DesktopScreen(desktop: Desktop, store: Store, leave: () -> Unit) {
    var surface by remember { mutableStateOf<DesktopSurface?>(null) }
    var menu by remember { mutableStateOf(false) }
    val density = LocalDensity.current
    val keyboard = WindowInsets.ime.getBottom(density)
    LaunchedEffect(keyboard) { desktop.covered(if (keyboard > 0) keyboard + with(density) { KEY_ROW.toPx() } else 0f) }
    BackHandler { menu = !menu }

    Box(Modifier.fillMaxSize().background(Color.Black)) {
        AndroidView({ DesktopSurface(it, desktop).also { s -> surface = s } }, Modifier.fillMaxSize())
        if (!desktop.live && desktop.question == null) Waiting(desktop.status, leave)
        if (store.prefs.stats && desktop.live) Stats(desktop, Modifier.align(Alignment.TopStart).displayCutoutPadding())
        if (keyboard > 0) KeyRow(desktop, Modifier.align(Alignment.BottomCenter).imePadding())
        if (desktop.live) Controls(desktop, menu, { menu = it }, { surface?.showKeyboard(keyboard == 0) }, leave, Modifier.align(Alignment.TopCenter).displayCutoutPadding())
        Column(Modifier.align(Alignment.BottomCenter).imePadding().padding(bottom = if (keyboard > 0) KEY_ROW else 0.dp)) {
            desktop.moving?.let { Transfer(it) { desktop.cancel(it.id) } }
            Notices(desktop)
        }
    }
    desktop.question?.let { Ask(it, desktop, leave) }
}

@Composable
private fun Waiting(status: String, leave: () -> Unit) {
    Column(Modifier.fillMaxSize().padding(32.dp), Arrangement.spacedBy(16.dp, Alignment.CenterVertically), Alignment.CenterHorizontally) {
        CircularProgressIndicator()
        Text(status, color = Color.White)
        TextButton(leave) { Text("Cancel") }
    }
}

@Composable
private fun Stats(desktop: Desktop, modifier: Modifier) {
    var text by remember { mutableStateOf("") }
    LaunchedEffect(desktop) {
        while (true) {
            text = desktop.stats()
            delay(500)
        }
    }
    if (text.isNotEmpty()) Text(text, modifier.background(Color(0xA0000000)).padding(6.dp, 2.dp), Color.White, style = MaterialTheme.typography.labelSmall, fontFamily = FontFamily.Monospace)
}

@Composable
private fun Notices(desktop: Desktop) {
    val host = remember { SnackbarHostState() }
    val notice = desktop.notice
    LaunchedEffect(notice) {
        if (notice != null) {
            if (host.showSnackbar(notice.text, notice.action, notice.action != null) == SnackbarResult.ActionPerformed) notice.act()
            if (desktop.notice === notice) desktop.notice = null
        }
    }
    SnackbarHost(host)
}

@Composable
private fun Transfer(m: Moving, cancel: () -> Unit) {
    Surface(Modifier.padding(12.dp).widthIn(max = 480.dp).fillMaxWidth(), RoundedCornerShape(12.dp), tonalElevation = 3.dp) {
        Row(Modifier.padding(start = 16.dp), Arrangement.spacedBy(8.dp), Alignment.CenterVertically) {
            Column(Modifier.weight(1f).padding(vertical = 8.dp), Arrangement.spacedBy(6.dp)) {
                Text("${if (m.sending) "Sending" else "Receiving"} ${m.name}", maxLines = 1)
                LinearProgressIndicator({ m.percent / 100f }, Modifier.fillMaxWidth())
            }
            IconButton(cancel) { Icon(Icons.Default.Close, "Stop") }
        }
    }
}

/** A small button that can be moved out of the way, and what is behind it. */
@Composable
private fun Controls(desktop: Desktop, open: Boolean, change: (Boolean) -> Unit, keyboard: () -> Unit, leave: () -> Unit, modifier: Modifier) {
    var at by remember { mutableStateOf(Offset.Zero) }
    val context = LocalContext.current
    val files = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { desktop.send(it) }
    val storage = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { desktop.maySave(it) }
    LaunchedEffect(desktop.unsaved) { if (desktop.unsaved != null) storage.launch(Manifest.permission.WRITE_EXTERNAL_STORAGE) }
    val record = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {
        if (it) desktop.useMicrophone(true) else desktop.notice = Notice("Slipstream may not record. The system's settings can change that.")
    }
    fun microphone() = when {
        desktop.microphone -> desktop.useMicrophone(false)
        ContextCompat.checkSelfPermission(context, Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED -> desktop.useMicrophone(true)
        else -> record.launch(Manifest.permission.RECORD_AUDIO)
    }
    Surface(
        modifier.offset { IntOffset(at.x.roundToInt(), at.y.roundToInt()) }.padding(4.dp).pointerInput(Unit) {
            detectDragGestures { e, by ->
                e.consume()
                at += by
            }
        },
        RoundedCornerShape(24.dp), MaterialTheme.colorScheme.surface.copy(alpha = if (open) 0.95f else 0.5f),
    ) {
        if (!open) {
            Icon(Icons.Default.MoreHoriz, "Menu", Modifier.clickable { change(true) }.padding(16.dp, 6.dp))
        } else {
            Row(verticalAlignment = Alignment.CenterVertically) {
                val then = { act: () -> Unit -> { act(); change(false) } }
                Tool(Icons.Default.Keyboard, "Keyboard", then(keyboard))
                Tool(if (desktop.touchpad) Icons.Default.Mouse else Icons.Default.TouchApp, if (desktop.touchpad) "Touchpad. Change to direct touch" else "Direct touch. Change to touchpad") {
                    desktop.useTouchpad(!desktop.touchpad)
                    desktop.notice = Notice(if (desktop.touchpad) "Your finger moves the pointer" else "You click what you touch")
                }
                var sizes by remember { mutableStateOf(false) }
                Box {
                    Tool(Icons.Default.AspectRatio, "Desktop size") { sizes = true }
                    DropdownMenu(sizes, { sizes = false }) {
                        for (f in Fit.entries) DropdownMenuItem(
                            { Text(if (f == Fit.Automatic) "Automatic size" else if (f == Fit.Device) "Size of this device" else "Its own size") },
                            { desktop.useFit(f); sizes = false; change(false) },
                            trailingIcon = { if (desktop.fit == f.ordinal) Icon(Icons.Default.Check, "Chosen") },
                        )
                    }
                }
                Tool(Icons.Default.ZoomIn, "Zoom", then(desktop::zoom))
                if (desktop.takesFiles) Tool(Icons.Default.UploadFile, "Send files", then { files.launch(arrayOf("*/*")) })
                if (desktop.takesMicrophone) Tool(if (desktop.microphone) Icons.Default.Mic else Icons.Default.MicOff, if (desktop.microphone) "Stop sharing the microphone" else "Share the microphone", ::microphone)
                Tool(Icons.AutoMirrored.Default.Logout, "Disconnect", leave)
                Tool(Icons.Default.Close, "Close the menu") { change(false) }
            }
        }
    }
}

@Composable
private fun Tool(icon: ImageVector, about: String, act: () -> Unit) = IconButton(act, Modifier.size(42.dp, 48.dp)) { Icon(icon, about) }

/** Keys that keyboards on phones do not have. */
@Composable
private fun KeyRow(desktop: Desktop, modifier: Modifier) {
    Surface(modifier.fillMaxWidth().height(KEY_ROW), tonalElevation = 2.dp) {
        Row(Modifier.horizontalScroll(rememberScrollState()), verticalAlignment = Alignment.CenterVertically) {
            Key("Esc") { desktop.tap(1) }
            Key("Tab") { desktop.tap(15) }
            listOf("Ctrl", "Alt", "Shift", "Win").forEachIndexed { i, name -> Key(name, desktop.modifiers and (1 shl i) != 0) { desktop.modifier(i) } }
            for ((name, code) in listOf("←" to 105, "↓" to 108, "↑" to 103, "→" to 106, "Del" to 111, "Home" to 102, "End" to 107, "PgUp" to 104, "PgDn" to 109, "Ins" to 110)) Key(name) { desktop.tap(code) }
            for (i in 1..12) Key("F$i") { desktop.tap(if (i <= 10) 58 + i else 76 + i) }
        }
    }
}

@Composable
private fun Key(name: String, held: Boolean = false, press: () -> Unit) {
    val colors = MaterialTheme.colorScheme
    Box(Modifier.height(KEY_ROW).clickable(onClick = press).background(if (held) colors.primary else Color.Transparent).widthIn(min = 44.dp).padding(horizontal = 12.dp), Alignment.Center) {
        Text(name, color = if (held) colors.onPrimary else colors.onSurface)
    }
}

@Composable
private fun Ask(q: Question, desktop: Desktop, leave: () -> Unit) = when (q) {
    is Question.Trust -> AlertDialog(
        onDismissRequest = {},
        title = { Text(if (q.changed) "This may be another computer" else "Is this the right computer?") },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), Arrangement.spacedBy(12.dp)) {
                Text(
                    if (q.changed) "${desktop.computer.title} identifies itself differently than before. Somebody may have set it up again, or pretends to be it. Only go on if you know why."
                    else "You connect to ${desktop.computer.title} for the first time. Compare this with the fingerprint that slip-host --show-key prints on that computer:",
                )
                SelectionContainer { Text(q.fingerprint.split(Regex("\\s+")).chunked(4).joinToString("\n") { it.joinToString(" ") }, fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodySmall) }
            }
        },
        confirmButton = { TextButton(desktop::trust) { Text(if (q.changed) "Trust it all the same" else "Connect") } },
        dismissButton = { TextButton(leave) { Text("Cancel") } },
    )
    is Question.Login -> Login(q, desktop, leave)
    is Question.Again -> AlertDialog(
        onDismissRequest = {}, title = { Text("Disconnected") }, text = { Text(q.why) },
        confirmButton = { TextButton(desktop::again) { Text("Connect again") } }, dismissButton = { TextButton(leave) { Text("Close") } },
    )
    is Question.Over -> AlertDialog(onDismissRequest = leave, title = { Text("Not connected") }, text = { Text(q.why) }, confirmButton = { TextButton(leave) { Text("Close") } })
}

@Composable
private fun Login(q: Question.Login, desktop: Desktop, leave: () -> Unit) {
    var user by rememberSaveable { mutableStateOf(desktop.computer.user) }
    var password by remember { mutableStateOf("") }
    var save by rememberSaveable { mutableStateOf(false) }
    AlertDialog(
        onDismissRequest = {},
        title = { Text("Log in to ${desktop.computer.title}") },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), Arrangement.spacedBy(8.dp)) {
                q.wrong?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                OutlinedTextField(user, { user = it }, label = { Text("User") }, singleLine = true, keyboardOptions = PASSWORD.copy(keyboardType = androidx.compose.ui.text.input.KeyboardType.Text, imeAction = androidx.compose.ui.text.input.ImeAction.Next))
                OutlinedTextField(password, { password = it }, label = { Text("Password") }, singleLine = true, keyboardOptions = PASSWORD, visualTransformation = PasswordVisualTransformation())
                Row(Modifier.clickable { save = !save }, verticalAlignment = Alignment.CenterVertically) {
                    Checkbox(save, { save = it })
                    Text("Remember on this device")
                }
            }
        },
        confirmButton = { TextButton({ desktop.login(user.trim(), password, save) }, enabled = user.isNotBlank()) { Text("Log in") } },
        dismissButton = { TextButton(leave) { Text("Cancel") } },
    )
}
