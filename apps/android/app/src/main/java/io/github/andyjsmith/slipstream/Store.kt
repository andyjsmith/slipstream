package io.github.andyjsmith.slipstream

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.content.edit
import org.json.JSONArray
import org.json.JSONObject
import java.security.KeyStore
import java.util.UUID
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

data class Computer(val id: String = UUID.randomUUID().toString(), val name: String = "", val address: String = "", val user: String = "",
    /** A place in [Fit], or null for the one of the settings. */
    val fit: Int? = null,
) {
    val title get() = name.ifBlank { address.removePrefix("slip://") }
}

enum class Sizes(val title: String, val more: Int) { Small("Small", -50), Automatic("Automatic", 0), Large("Large", 50) }

/** Which size a desktop has. The order is that of the native half. */
enum class Fit(val title: String, val about: String) {
    Automatic("Automatic", "Computers with a monitor keep their resolution. Others, such as virtual machines, get the size of this device."),
    Device("Always resize", "The desktop always gets the size of this device, where the host can do that."),
    Host("Never resize", "The desktop keeps its resolution, and is shown smaller or larger."),
}

data class Prefs(
    val touchpad: Boolean = true,
    val fit: Int = 0,
    val sizes: Sizes = Sizes.Automatic,
    val fps: Int = 0,
    val quality: Int = 75,
    val mbps: Int = 0,
    val mode: Int = 0,
    val sound: Boolean = true,
    val clipboard: Boolean = true,
    val stats: Boolean = false,
)

/** What to ask the host for: width, height, and percent. */
data class Shape(val width: Int, val height: Int, val scale: Int)

/** The longest side that phones decode quickly without help from their graphics processor. */
private const val LONGEST = 2560

/** A desktop as wide as the device is long, so that turning it does not rearrange the windows there. */
fun shapeFor(width: Int, height: Int, density: Float, sizes: Sizes): Shape {
    val (long, short) = max(width, height) to min(width, height)
    val less = min(1f, LONGEST / long.toFloat())
    val even = { n: Int -> max(200, (n * less).roundToInt()) / 2 * 2 }
    // As large as in other apps, but with room for a window about as wide as on a small laptop.
    val most = density * less * 100
    val scale = min(most, long * less / 1280f * 100) / 25
    return Shape(even(long), even(short), (scale.roundToInt() * 25 + sizes.more).coerceIn(100, 300))
}

class Store(context: Context) {
    private val saved = context.getSharedPreferences("slipstream", Context.MODE_PRIVATE)

    var computers by mutableStateOf(load())
        private set
    var prefs by mutableStateOf(loadPrefs())
        private set

    private fun load(): List<Computer> = runCatching {
        val all = JSONArray(saved.getString("computers", "[]"))
        (0 until all.length()).map { all.getJSONObject(it) }.map { Computer(it.getString("id"), it.optString("name"), it.getString("address"), it.optString("user"), it.optInt("fit", -1).takeIf { f -> f in Fit.entries.indices }) }
    }.getOrDefault(emptyList())

    private fun write(all: List<Computer>) {
        computers = all
        val json = JSONArray(all.map { JSONObject().put("id", it.id).put("name", it.name).put("address", it.address).put("user", it.user).put("fit", it.fit) })
        saved.edit { putString("computers", json.toString()) }
    }

    fun put(c: Computer) = write(if (computers.any { it.id == c.id }) computers.map { if (it.id == c.id) c else it } else computers + c)

    fun remove(c: Computer) {
        write(computers.filter { it.id != c.id })
        setPassword(c.id, null)
        // Another entry may be for the same host.
        val host = Core.hostOf(c.address)
        if (computers.none { Core.hostOf(it.address) == host }) Core.forget(c.address)
    }

    /** Puts it first in the list. */
    fun used(c: Computer) = write(listOf(c) + computers.filter { it.id != c.id })

    private fun loadPrefs(): Prefs {
        val d = Prefs()
        return Prefs(
            saved.getBoolean("touchpad", d.touchpad), saved.getInt("fit", d.fit).coerceIn(Fit.entries.indices),
            Sizes.entries.getOrElse(saved.getInt("sizes", d.sizes.ordinal)) { d.sizes }, saved.getInt("fps", d.fps), saved.getInt("quality", d.quality),
            saved.getInt("mbps", d.mbps), saved.getInt("mode", d.mode), saved.getBoolean("sound", d.sound), saved.getBoolean("clipboard", d.clipboard),
            saved.getBoolean("stats", d.stats),
        )
    }

    fun change(p: Prefs) {
        prefs = p
        saved.edit {
            putBoolean("touchpad", p.touchpad).putInt("fit", p.fit).putInt("sizes", p.sizes.ordinal).putInt("fps", p.fps)
            putInt("quality", p.quality).putInt("mbps", p.mbps).putInt("mode", p.mode).putBoolean("sound", p.sound).putBoolean("clipboard", p.clipboard)
            putBoolean("stats", p.stats)
        }
    }

    // Passwords are encrypted with a key that never leaves the device's key store.

    private fun key(): SecretKey {
        val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (store.getKey("passwords", null) as? SecretKey)?.let { return it }
        val use = KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT
        val spec = KeyGenParameterSpec.Builder("passwords", use).setBlockModes(KeyProperties.BLOCK_MODE_GCM).setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
        return KeyGenerator.getInstance("AES", "AndroidKeyStore").apply { init(spec.build()) }.generateKey()
    }

    fun setPassword(id: String, password: String?) {
        val text = password?.let {
            runCatching {
                val c = Cipher.getInstance("AES/GCM/NoPadding").apply { init(Cipher.ENCRYPT_MODE, key()) }
                Base64.encodeToString(c.iv + c.doFinal(it.toByteArray()), Base64.NO_WRAP)
            }.getOrNull()
        }
        saved.edit { if (text == null) remove("password $id") else putString("password $id", text) }
    }

    fun hasPassword(id: String) = saved.contains("password $id")

    fun password(id: String): String? = saved.getString("password $id", null)?.let {
        runCatching {
            val all = Base64.decode(it, Base64.NO_WRAP)
            val c = Cipher.getInstance("AES/GCM/NoPadding").apply { init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(128, all, 0, 12)) }
            String(c.doFinal(all, 12, all.size - 12))
        }.getOrNull()
    }
}
