package dev.screencast.app

import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import android.provider.Settings
import dev.screencast.core.Address
import dev.screencast.core.CAN_ASK_CAMERA
import dev.screencast.core.CAN_CAST
import dev.screencast.core.CAN_FILES
import dev.screencast.core.CAN_TEXT
import dev.screencast.core.Device
import dev.screencast.core.Pairings
import dev.screencast.core.Quality
import dev.screencast.core.SignalingConnection
import dev.screencast.core.hexToBytes
import dev.screencast.core.randomHex
import dev.screencast.core.toHex
import org.json.JSONObject

/** The name the user gave this device, or its model. */
fun deviceName(context: Context): String =
    Settings.Global.getString(context.contentResolver, "device_name")?.takeIf { it.isNotBlank() } ?: Build.MODEL

fun isTv(context: Context): Boolean = context.packageManager.run {
    hasSystemFeature(PackageManager.FEATURE_LEANBACK) || hasSystemFeature("amazon.hardware.fire_tv")
}

/** What this device can do. A TV only shows casts. */
fun abilities(context: Context): List<String> = when {
    isTv(context) -> listOf(CAN_CAST)
    // Before Android 10, apps need a permission for all files to save one in Downloads.
    Build.VERSION.SDK_INT < 29 -> listOf(CAN_CAST, CAN_TEXT)
    else -> listOf(CAN_CAST, CAN_TEXT, CAN_FILES)
} + listOfNotNull(
    CAN_ASK_CAMERA.takeIf { !isTv(context) && context.packageManager.hasSystemFeature(PackageManager.FEATURE_CAMERA_ANY) },
)

/** How this device introduces itself. */
fun thisDevice(context: Context, supported: List<Quality> = emptyList()) =
    Device(deviceName(context), supported, PairingStore(context), abilities(context))

/** A paired device that text or files can be exchanged with. */
data class KnownDevice(
    val id: String,
    val name: String,
    /** Where it was last. */
    val address: Address?,
    val can: List<String>,
    /** Its files arrive without asking. */
    val alwaysAccept: Boolean,
)

/** Keeps pairing keys in the app's private storage, which is left out of backups. */
class PairingStore(context: Context) : Pairings {
    private val keys = context.getSharedPreferences("pairings", Context.MODE_PRIVATE)
    private val known = context.getSharedPreferences("devices", Context.MODE_PRIVATE)
    private val settings = settings(context)

    override val ownId: String
        get() = synchronized(PairingStore) {
            settings.getString("id", null) ?: randomHex(8).also { settings.edit().putString("id", it).commit() }
        }

    override fun keyFor(id: String): ByteArray? =
        keys.getString(id, null)?.let { runCatching { it.hexToBytes() }.getOrNull() }

    override fun save(id: String, name: String, key: ByteArray) {
        keys.edit().putString(id, key.toHex()).commit()
    }

    fun count(): Int = keys.all.size

    fun forgetAll() {
        keys.edit().clear().commit()
        known.edit().clear().commit()
    }

    fun forget(id: String) {
        keys.edit().remove(id).commit()
        known.edit().remove(id).commit()
    }

    /** Remembers where a paired device is and what it can do. */
    fun met(connection: SignalingConnection) = change(connection.peerId) {
        put("name", connection.peerName)
        put("can", connection.peerCan.joinToString(","))
        // One that can't answer has no address. The old one may work again later.
        connection.peerAddress?.let { put("host", it.host).put("port", it.port) }
    }

    fun setAlwaysAccept(id: String, on: Boolean) = change(id) { put("alwaysAccept", on) }

    private fun change(id: String, edit: JSONObject.() -> Unit) = synchronized(PairingStore) {
        known.edit().putString(id, read(id).apply(edit).toString()).apply()
    }

    private fun read(id: String) = runCatching { JSONObject(known.getString(id, null).orEmpty()) }.getOrElse { JSONObject() }

    fun device(id: String): KnownDevice? {
        if (!keys.contains(id) || !known.contains(id)) return null
        val saved = read(id)
        val address = saved.optString("host").takeIf { it.isNotEmpty() }?.let { Address(it, saved.optInt("port")) }
        return KnownDevice(id, saved.optString("name"), address, saved.optString("can").split(','), saved.optBoolean("alwaysAccept"))
    }

    /** The ones that take text or files. */
    fun sharers(): List<KnownDevice> = known.all.keys.mapNotNull(::device)
        .filter { CAN_TEXT in it.can || CAN_FILES in it.can }.sortedBy { it.name }

    private companion object
}
