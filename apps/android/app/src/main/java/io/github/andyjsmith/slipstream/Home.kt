package io.github.andyjsmith.slipstream

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.DesktopWindows
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Card
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExtendedFloatingActionButton
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Slider
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlin.math.roundToInt

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun Home(store: Store, open: (Computer) -> Unit) {
    var editing by remember { mutableStateOf<Computer?>(null) }
    var settings by rememberSaveable { mutableStateOf(false) }
    if (settings) {
        SettingsScreen(store) { settings = false }
        return
    }
    Scaffold(
        topBar = {
            TopAppBar(title = { Text("Slipstream") }, actions = { IconButton({ settings = true }) { Icon(Icons.Default.Settings, "Settings") } })
        },
        floatingActionButton = { ExtendedFloatingActionButton({ Text("Add") }, { Icon(Icons.Default.Add, "Add") }, { editing = Computer() }) },
    ) { inside ->
        if (store.computers.isEmpty()) {
            Column(Modifier.fillMaxSize().padding(inside).padding(32.dp), Arrangement.spacedBy(12.dp, Alignment.CenterVertically), Alignment.CenterHorizontally) {
                Icon(Icons.Default.DesktopWindows, null, Modifier.size(56.dp), MaterialTheme.colorScheme.primary)
                Text("No computers yet", style = MaterialTheme.typography.titleLarge)
                Text("Add one that runs slip-host, by its name or address.", textAlign = TextAlign.Center, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
        val around = PaddingValues(16.dp, inside.calculateTopPadding() + 8.dp, 16.dp, inside.calculateBottomPadding() + 88.dp)
        LazyVerticalGrid(GridCells.Adaptive(300.dp), Modifier.fillMaxSize(), contentPadding = around, verticalArrangement = Arrangement.spacedBy(12.dp), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            items(store.computers, key = { it.id }) { c -> ComputerCard(c, { open(c) }, { editing = c }, { store.remove(c) }) }
        }
    }
    editing?.let { c ->
        EditDialog(c, store.hasPassword(c.id), { editing = null }) { new, password ->
            store.put(new)
            if (password != null) store.setPassword(new.id, password.ifEmpty { null })
            editing = null
        }
    }
}

@Composable
private fun ComputerCard(c: Computer, open: () -> Unit, edit: () -> Unit, remove: () -> Unit) {
    var menu by remember { mutableStateOf(false) }
    Card(Modifier.fillMaxWidth().clickable(onClickLabel = "Connect", onClick = open)) {
        Row(Modifier.padding(start = 16.dp, top = 12.dp, bottom = 12.dp, end = 4.dp), Arrangement.spacedBy(16.dp), Alignment.CenterVertically) {
            Icon(Icons.Default.DesktopWindows, null, Modifier.size(32.dp), MaterialTheme.colorScheme.primary)
            Column(Modifier.weight(1f)) {
                Text(c.title, style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                val under = listOfNotNull(c.user.ifBlank { null }, c.address.removePrefix("slip://").takeIf { c.name.isNotBlank() }).joinToString(" on ")
                if (under.isNotEmpty()) Text(under, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            Box {
                IconButton({ menu = true }) { Icon(Icons.Default.MoreVert, "More for ${c.title}") }
                DropdownMenu(menu, { menu = false }) {
                    DropdownMenuItem({ Text("Edit") }, { menu = false; edit() })
                    DropdownMenuItem({ Text("Remove") }, { menu = false; remove() })
                }
            }
        }
    }
}

private val PLAIN = KeyboardOptions(KeyboardCapitalization.None, autoCorrectEnabled = false, imeAction = ImeAction.Next)
val PASSWORD = KeyboardOptions(KeyboardCapitalization.None, autoCorrectEnabled = false, keyboardType = KeyboardType.Password, imeAction = ImeAction.Done)

@Composable
private fun EditDialog(old: Computer, hasPassword: Boolean, close: () -> Unit, save: (Computer, String?) -> Unit) {
    var name by rememberSaveable { mutableStateOf(old.name) }
    var address by rememberSaveable { mutableStateOf(old.address) }
    var user by rememberSaveable { mutableStateOf(old.user) }
    var password by remember { mutableStateOf<String?>(null) }
    AlertDialog(
        onDismissRequest = close,
        title = { Text(if (old.address.isEmpty()) "Add a computer" else "Edit") },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), Arrangement.spacedBy(8.dp)) {
                OutlinedTextField(address, { address = it }, label = { Text("Address") }, placeholder = { Text("office or 192.168.1.20") }, singleLine = true, keyboardOptions = PLAIN.copy(keyboardType = KeyboardType.Uri))
                OutlinedTextField(name, { name = it }, label = { Text("Name (optional)") }, singleLine = true)
                OutlinedTextField(user, { user = it }, label = { Text("User (optional)") }, singleLine = true, keyboardOptions = PLAIN)
                OutlinedTextField(
                    password.orEmpty(), { password = it }, label = { Text("Password (optional)") }, singleLine = true, keyboardOptions = PASSWORD, visualTransformation = PasswordVisualTransformation(),
                    supportingText = { Text(if (hasPassword && password == null) "One is saved. Type to replace it." else "Without one, you are asked each time.") },
                )
            }
        },
        confirmButton = { TextButton({ save(old.copy(name = name.trim(), address = address.trim(), user = user.trim()), password) }, enabled = address.isNotBlank()) { Text("Save") } },
        dismissButton = { TextButton(close) { Text("Cancel") } },
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun SettingsScreen(store: Store, back: () -> Unit) {
    val p = store.prefs
    BackHandler(onBack = back)
    Scaffold(topBar = {
        TopAppBar(title = { Text("Settings") }, navigationIcon = { IconButton(back) { Icon(Icons.AutoMirrored.Default.ArrowBack, "Back") } })
    }) { inside ->
        Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(inside).padding(horizontal = 16.dp).widthIn(max = 640.dp), Arrangement.spacedBy(4.dp)) {
            Title("Touch")
            Choice(listOf("Touchpad", "Direct"), if (p.touchpad) 0 else 1) { store.change(p.copy(touchpad = it == 0)) }
            Hint(if (p.touchpad) "Your finger moves the pointer from wherever you touch." else "You click what you touch.")
            Title("Picture")
            Text("Desktop size", Modifier.padding(top = 8.dp))
            Choice(Fit.entries.map { it.title }, p.fit) { store.change(p.copy(fit = it)) }
            Hint(Fit.entries[p.fit].about + " The menu of a desktop can change it for that computer.")
            if (p.fit != Fit.Host.ordinal) {
                Text("Size of text and windows", Modifier.padding(top = 8.dp))
                Choice(Sizes.entries.map { it.title }, p.sizes.ordinal) { store.change(p.copy(sizes = Sizes.entries[it])) }
            }
            Text("What matters most", Modifier.padding(top = 8.dp))
            Choice(listOf("Speed", "Less work for the host", "Little data"), p.mode) { store.change(p.copy(mode = it)) }
            Text("Frame rate limit", Modifier.padding(top = 8.dp))
            val rates = listOf(0, 30, 60, 120)
            Choice(rates.map { if (it == 0) "The host's" else "$it FPS" }, rates.indexOf(p.fps)) { store.change(p.copy(fps = rates[it])) }
            Text("Bandwidth limit", Modifier.padding(top = 8.dp))
            val limits = listOf(0, 5, 20, 50)
            Choice(limits.map { if (it == 0) "Automatic" else "$it Mbps" }, limits.indexOf(p.mbps)) { store.change(p.copy(mbps = limits[it])) }
            var quality by remember { mutableFloatStateOf(p.quality.toFloat()) }
            Text("Sharpness of moving pictures: ${quality.roundToInt()}", Modifier.padding(top = 8.dp))
            Slider(quality, { quality = it }, valueRange = 10f..100f, onValueChangeFinished = { store.change(p.copy(quality = quality.roundToInt())) })
            Toggle("Show statistics", "Frame rate, bandwidth, and delay.", p.stats) { store.change(p.copy(stats = it)) }
            Title("Sharing")
            Toggle("Sound", "Play the desktop's sound here.", p.sound) { store.change(p.copy(sound = it)) }
            Toggle("Clipboard", "What you copy on one side can be pasted on the other.", p.clipboard) { store.change(p.copy(clipboard = it)) }
            Hint("Slipstream ${version()}. Changes count from the next connection on.")
            Box(Modifier.padding(bottom = 24.dp))
        }
    }
}

@Composable
private fun version(): String {
    val context = androidx.compose.ui.platform.LocalContext.current
    return remember { context.packageManager.getPackageInfo(context.packageName, 0).versionName.orEmpty() }
}

@Composable
private fun Title(text: String) = Text(text, Modifier.padding(top = 20.dp, bottom = 4.dp), style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.primary)

@Composable
private fun Hint(text: String) = Text(text, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)

@Composable
private fun Toggle(title: String, about: String, on: Boolean, change: (Boolean) -> Unit) {
    Row(Modifier.fillMaxWidth().clickable { change(!on) }.padding(vertical = 8.dp), Arrangement.spacedBy(16.dp), Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Text(title)
            Hint(about)
        }
        Switch(on, change)
    }
}

@OptIn(androidx.compose.foundation.layout.ExperimentalLayoutApi::class)
@Composable
private fun Choice(all: List<String>, chosen: Int, choose: (Int) -> Unit) {
    androidx.compose.foundation.layout.FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        all.forEachIndexed { i, t -> FilterChip(i == chosen, { choose(i) }, { Text(t) }) }
    }
}
