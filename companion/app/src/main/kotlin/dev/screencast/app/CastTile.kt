package dev.screencast.app

import android.annotation.SuppressLint
import android.app.Activity
import android.app.PendingIntent
import android.app.StatusBarManager
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.graphics.drawable.Icon
import android.os.Build
import android.os.Bundle
import android.service.quicksettings.Tile
import android.service.quicksettings.TileService
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContracts.StartActivityForResult
import androidx.annotation.RequiresApi
import androidx.lifecycle.lifecycleScope
import dev.screencast.core.Address
import kotlinx.coroutines.Job
import kotlinx.coroutines.MainScope
import kotlinx.coroutines.launch

/** The Quick Settings button. Casts to the TV used last, or stops the current cast. */
class CastTile : TileService() {
    private var updates: Job? = null

    override fun onStartListening() {
        updates?.cancel()
        updates = MainScope().launch { CastService.state.collect(::show) }
    }

    override fun onStopListening() {
        updates?.cancel()
    }

    override fun onTileAdded() = setAdded(this, true)
    override fun onTileRemoved() = setAdded(this, false)

    override fun onClick() {
        when (CastService.state.value) {
            is CastState.Idle -> {
                val next = if (lastReceiver(this) == null) MainActivity::class.java else TileCastActivity::class.java
                if (isLocked) unlockAndRun { open(next) } else open(next)
            }
            is CastState.Pairing -> open(MainActivity::class.java) // That's where the PIN goes.
            is CastState.Connecting, is CastState.Casting -> startService(CastService.stopIntent(this))
        }
    }

    private fun show(state: CastState) {
        val tile = qsTile ?: return
        tile.state = if (state is CastState.Idle) Tile.STATE_INACTIVE else Tile.STATE_ACTIVE
        if (Build.VERSION.SDK_INT >= 29) {
            tile.subtitle = when (state) {
                is CastState.Idle -> lastReceiver(this)?.name ?: "Choose a TV"
                is CastState.Connecting -> "Connecting…"
                is CastState.Pairing -> "Needs a PIN"
                is CastState.Casting -> if (state.reconnecting) "Reconnecting…" else state.receiver
            }
        }
        tile.updateTile()
    }

    companion object {
        /** Whether the app can offer to add the button. */
        fun canOffer(context: Context) = Build.VERSION.SDK_INT >= 33 && !settings(context).getBoolean("tile", false)

        private fun setAdded(context: Context, added: Boolean) {
            settings(context).edit().putBoolean("tile", added).apply()
        }

        /** Android asks the user. Calls [onAdded] if the button is there afterwards. */
        @RequiresApi(33)
        fun offer(context: Context, onAdded: () -> Unit) {
            context.getSystemService(StatusBarManager::class.java).requestAddTileService(
                ComponentName(context, CastTile::class.java),
                context.getString(R.string.tile_name),
                Icon.createWithResource(context, R.drawable.ic_cast),
                context.mainExecutor,
            ) { result ->
                if (result == StatusBarManager.TILE_ADD_REQUEST_RESULT_TILE_ADDED ||
                    result == StatusBarManager.TILE_ADD_REQUEST_RESULT_TILE_ALREADY_ADDED
                ) {
                    setAdded(context, true)
                    onAdded()
                }
            }
        }
    }
}

/** Opens a screen of the app from a Quick Settings button. */
@SuppressLint("StartActivityAndCollapseDeprecated") // The replacement needs Android 14.
fun TileService.open(activity: Class<out Activity>) {
    val intent = Intent(this, activity).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    if (Build.VERSION.SDK_INT >= 34) {
        startActivityAndCollapse(PendingIntent.getActivity(this, 0, intent, PendingIntent.FLAG_IMMUTABLE))
    } else {
        @Suppress("DEPRECATION") startActivityAndCollapse(intent)
    }
}

/**
 * Asks to capture the screen without opening the app, so the user stays where they were.
 * A tile can't ask this itself.
 */
class TileCastActivity : ComponentActivity() {
    private lateinit var address: Address

    private val askToCapture = registerForActivityResult(StartActivityForResult()) { result ->
        result.data?.let { CastService.start(this, address, it, fromTile = true) }
        finish()
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val last = lastReceiver(this) ?: return finish()
        address = last.address
        CastService.restore(this)
        // The TV may have a new address by now, so look for it while the user answers.
        lifecycleScope.launch {
            Discovery.receivers(this@TileCastActivity).collect { found ->
                found.firstOrNull { it.id == last.id }?.let { address = it.address }
            }
        }
        if (savedInstanceState == null) askToCapture.launch(captureIntent(this))
    }
}

/** The TV this phone last cast to. */
fun lastReceiver(context: Context): FoundReceiver? = settings(context).run {
    FoundReceiver(
        getString("lastId", null) ?: return null,
        getString("lastName", null) ?: return null,
        getString("lastAddress", null)?.let(Address::parse) ?: return null,
    )
}

fun rememberReceiver(context: Context, receiver: FoundReceiver) = settings(context).edit()
    .putString("lastId", receiver.id)
    .putString("lastName", receiver.name)
    .putString("lastAddress", "${receiver.address.host}:${receiver.address.port}")
    .apply()
