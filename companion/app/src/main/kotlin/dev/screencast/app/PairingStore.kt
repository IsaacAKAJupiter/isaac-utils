package dev.screencast.app

import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import android.provider.Settings
import dev.screencast.core.Pairings
import dev.screencast.core.hexToBytes
import dev.screencast.core.randomHex
import dev.screencast.core.toHex

/** The name the user gave this device, or its model. */
fun deviceName(context: Context): String =
    Settings.Global.getString(context.contentResolver, "device_name")?.takeIf { it.isNotBlank() } ?: Build.MODEL

fun isTv(context: Context): Boolean = context.packageManager.run {
    hasSystemFeature(PackageManager.FEATURE_LEANBACK) || hasSystemFeature("amazon.hardware.fire_tv")
}

/** Keeps pairing keys in the app's private storage, which is left out of backups. */
class PairingStore(context: Context) : Pairings {
    private val keys = context.getSharedPreferences("pairings", Context.MODE_PRIVATE)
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
    }

    private companion object
}
