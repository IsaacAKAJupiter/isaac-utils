package dev.screencast.app

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.content.res.Configuration
import android.hardware.display.DisplayManager
import android.media.projection.MediaProjection
import android.media.projection.MediaProjectionManager
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.util.DisplayMetrics
import android.util.Log
import android.view.Display
import dev.screencast.core.Address
import dev.screencast.core.Quality
import dev.screencast.core.RejectedException
import dev.screencast.core.VideoSize
import java.io.IOException
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.MainScope
import kotlinx.coroutines.cancel
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

sealed interface CastState {
    data class Idle(val message: String? = null) : CastState
    data object Connecting : CastState
    data class Pairing(val receiver: String, val lastWasWrong: Boolean) : CastState
    /** [reducedBy] says why the quality is lower than the user asked for, if it is. */
    data class Casting(
        val receiver: String,
        val quality: Quality,
        val reducedBy: String?,
        val reconnecting: Boolean = false,
    ) : CastState
}

/** Keeps casting while other apps are on screen. Android requires a service for screen capture. */
class CastService : Service() {
    private val scope: CoroutineScope = MainScope()
    private var job: Job? = null
    private var capturer: ScreenCapturer? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            job?.cancel() ?: stopSelf()
            return START_NOT_STICKY
        }
        if (intent?.action == ACTION_SOUND) {
            setSound(this, !sound.value)
            if (job == null) stopSelf()
            return START_NOT_STICKY
        }
        val address = intent?.getStringExtra(EXTRA_ADDRESS)?.let(Address::parse)
        @Suppress("DEPRECATION")
        val permission = intent?.getParcelableExtra<Intent>(EXTRA_PERMISSION)
        if (address == null || permission == null || job != null) return START_NOT_STICKY

        // Must come before getMediaProjection on Android 14+.
        if (Build.VERSION.SDK_INT >= 29) {
            startForeground(1, notification(), ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION)
        } else {
            startForeground(1, notification())
        }
        val projection = getSystemService(MediaProjectionManager::class.java)
            .getMediaProjection(android.app.Activity.RESULT_OK, permission)
        if (projection == null) {
            state.value = CastState.Idle("Android did not allow screen capture. Try again.")
            stopSelf()
            return START_NOT_STICKY
        }
        state.value = CastState.Connecting
        paused.value = false
        pins.tryReceive() // Drops one left over from an earlier cast.
        scope.launch {
            combine(sound, state.map(::isReconnecting)) { on, lost -> on to lost }
                .distinctUntilChanged().drop(1)
                .collect { getSystemService(NotificationManager::class.java).notify(1, notification()) }
        }
        job = scope.launch { state.value = CastState.Idle(cast(address, projection)) }
            .also { it.invokeOnCompletion { stopSelf() } }
        return START_NOT_STICKY
    }

    /** Returns a message to show, or null if the user ended the cast. */
    private suspend fun cast(address: Address, projection: MediaProjection): String? {
        val source = Rtc.factory(this).createVideoSource(false)
        val capture = ScreenCapturer(projection, source)
        capturer = capture
        projection.registerCallback(object : MediaProjection.Callback() {
            // The user stopped sharing from Android's own controls, or locked the phone.
            override fun onStop() { job?.cancel() }
            override fun onCapturedContentResize(width: Int, height: Int) = capture.resize(VideoSize(width, height))
        }, Handler(Looper.getMainLooper()))

        return try {
            send(this, address, source, projection, sound, quality, paused, askPin = { receiver, lastWasWrong ->
                state.value = CastState.Pairing(receiver, lastWasWrong)
                pins.receive().also { state.value = CastState.Connecting }
            }, onLink = { works ->
                state.update { (it as? CastState.Casting)?.copy(reconnecting = !works) ?: it }
            }) { receiver, agreed, reducedBy ->
                capture.start(screenSize(), agreed.longSide)
                state.update { CastState.Casting(receiver, agreed, reducedBy, isReconnecting(it)) }
            }
        } catch (e: CancellationException) {
            state.value = CastState.Idle()
            throw e
        } catch (e: RejectedException) {
            e.message
        } catch (e: IOException) {
            Log.w(TAG, "Could not connect", e)
            "Could not connect to ${address.host}. Is the app open on the TV, and are both on the same Wi-Fi?"
        } catch (e: Exception) {
            Log.e(TAG, "Cast failed", e)
            "Casting failed: ${e.message}"
        } finally {
            capturer = null
            capture.stop()
            projection.stop()
            PhoneSpeaker.setMuted(this, false)
            source.dispose()
        }
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        // Android 14+ reports rotation through onCapturedContentResize instead.
        if (Build.VERSION.SDK_INT < 34) capturer?.resize(screenSize())
    }

    override fun onDestroy() {
        scope.cancel()
        super.onDestroy()
    }

    @Suppress("DEPRECATION")
    private fun screenSize(): VideoSize {
        val metrics = DisplayMetrics()
        getSystemService(DisplayManager::class.java).getDisplay(Display.DEFAULT_DISPLAY).getRealMetrics(metrics)
        return VideoSize(metrics.widthPixels, metrics.heightPixels)
    }

    private fun notification(): Notification {
        val stop = PendingIntent.getService(this, 0, stopIntent(this), PendingIntent.FLAG_IMMUTABLE)
        val open = PendingIntent.getActivity(
            this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE
        )
        val builder = if (Build.VERSION.SDK_INT >= 26) {
            getSystemService(NotificationManager::class.java).createNotificationChannel(
                NotificationChannel(CHANNEL, "Casting", NotificationManager.IMPORTANCE_LOW)
            )
            Notification.Builder(this, CHANNEL)
        } else {
            @Suppress("DEPRECATION") Notification.Builder(this)
        }
        return builder
            .setSmallIcon(R.drawable.ic_cast)
            .setContentTitle(if (isReconnecting(state.value)) "Reconnecting to the TV…" else "Casting your screen")
            .setContentIntent(open)
            .setOngoing(true)
            .addAction(Notification.Action.Builder(null, "Stop", stop).build())
            .apply {
                if (SoundSender.supported) {
                    val label = if (sound.value) "Turn sound off" else "Turn sound on"
                    addAction(Notification.Action.Builder(null, label, soundAction(open)).build())
                }
            }
            .build()
    }

    /** Only an open app can ask for the permission sound needs, so without it the button opens the app. */
    private fun soundAction(openApp: PendingIntent): PendingIntent =
        if (!SoundSender.canSendSound(this)) openApp
        else PendingIntent.getService(
            this, 1, Intent(this, CastService::class.java).setAction(ACTION_SOUND), PendingIntent.FLAG_IMMUTABLE
        )

    companion object {
        private const val TAG = "Screencast"
        private const val CHANNEL = "cast"
        private const val ACTION_STOP = "stop"
        private const val ACTION_SOUND = "sound"
        private const val EXTRA_ADDRESS = "address"
        private const val EXTRA_PERMISSION = "permission"

        val state = MutableStateFlow<CastState>(CastState.Idle())
        private fun isReconnecting(state: CastState) = state is CastState.Casting && state.reconnecting

        val sound = MutableStateFlow(false)

        /** PINs the user typed. */
        val pins = Channel<String>(Channel.CONFLATED)

        /** Changed from the phone or the TV. */
        val paused = MutableStateFlow(false)

        /** What the user would like. The devices may agree on less. */
        val quality = MutableStateFlow(Quality(DeviceLimits.RESOLUTIONS.first(), DeviceLimits.FRAME_RATES.first()))

        fun setQuality(context: Context, wanted: Quality) {
            settings(context).edit().putInt("longSide", wanted.longSide).putInt("fps", wanted.fps).apply()
            quality.value = wanted
        }

        fun setSound(context: Context, on: Boolean) {
            settings(context).edit().putBoolean("sound", on).apply()
            sound.value = on
        }

        /** Call when the app opens. */
        fun restore(context: Context) {
            quality.value = settings(context).let {
                Quality(it.getInt("longSide", quality.value.longSide), it.getInt("fps", quality.value.fps))
            }
            sound.value = settings(context).getBoolean("sound", false) && SoundSender.canSendSound(context)
            // Only needed if the app was killed in the middle of a cast.
            if (state.value is CastState.Idle) PhoneSpeaker.setMuted(context, false)
        }

        fun startIntent(context: Context, address: String, permission: Intent): Intent =
            Intent(context, CastService::class.java)
                .putExtra(EXTRA_ADDRESS, address)
                .putExtra(EXTRA_PERMISSION, permission)

        fun stopIntent(context: Context): Intent = Intent(context, CastService::class.java).setAction(ACTION_STOP)
    }
}
