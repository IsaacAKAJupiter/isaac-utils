package dev.screencast.app

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.wifi.WifiManager
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import android.util.Log
import kotlinx.coroutines.Job
import kotlinx.coroutines.MainScope
import kotlinx.coroutines.cancel
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch

/** The one receiver, which runs while the receive screen or [SoundService] needs it. */
object Receiving {
    private val scope = MainScope()
    private var receiver: Receiver? = null
    private var users = 0
    private var job: Job? = null

    /** While it listens, [Sharing] doesn't, as there is only one port. */
    val inUse = MutableStateFlow(false)

    fun receiver(context: Context): Receiver =
        receiver ?: Receiver(context.applicationContext).also { receiver = it }

    /** Call from the main thread, as with [release]. */
    fun hold(context: Context) {
        if (users++ > 0) return
        inUse.value = true
        val receiver = receiver(context)
        val before = job
        job = scope.launch {
            before?.cancelAndJoin() // Frees the port.
            launch { SoundService.startWhenNeeded(context.applicationContext, receiver) }
            receiver.run()
        }
    }

    fun release() {
        if (--users > 0) return
        job?.cancel()
        inUse.value = false
    }
}

/** Keeps sound from another device playing while other apps are open or the phone is locked. */
class SoundService : Service() {
    private val scope = MainScope()
    private val receiver by lazy { Receiving.receiver(this) }
    private val awake by lazy {
        getSystemService(PowerManager::class.java).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "screencast:sound")
    }

    // Keeps the Wi-Fi from napping between packets. Since Android 14 it only works while the app is on screen.
    @Suppress("DEPRECATION")
    private val wifi by lazy {
        applicationContext.getSystemService(WifiManager::class.java)
            .createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "screencast:sound")
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        val notification = notification(receiver.state.value)
        if (Build.VERSION.SDK_INT >= 29) {
            startForeground(ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK)
        } else {
            startForeground(ID, notification)
        }
        Receiving.hold(this)
        scope.launch {
            receiver.state.map { it.copy(stats = "") }.distinctUntilChanged().collectLatest { state ->
                setAwake(state.playsSound && !state.paused && !state.lost)
                if (state.playsSound) {
                    getSystemService(NotificationManager::class.java).notify(ID, notification(state))
                } else {
                    delay(LINGER_MS) // The sender may be starting over.
                    stopSelf()
                }
            }
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_STOP -> {
                receiver.stopCast()
                stopSelf()
            }
            ACTION_PAUSE -> scope.launch { receiver.setPaused(!receiver.state.value.paused) }
        }
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        scope.cancel()
        setAwake(false)
        Receiving.release()
        super.onDestroy()
    }

    private fun setAwake(on: Boolean) {
        if (on == awake.isHeld) return
        if (on) {
            awake.acquire()
            wifi.acquire()
        } else {
            awake.release()
            wifi.release()
        }
    }

    private fun notification(state: ReceiverState): Notification {
        val builder = if (Build.VERSION.SDK_INT >= 26) {
            getSystemService(NotificationManager::class.java).createNotificationChannel(
                NotificationChannel(CHANNEL, "Playing sound", NotificationManager.IMPORTANCE_LOW)
            )
            Notification.Builder(this, CHANNEL)
        } else {
            @Suppress("DEPRECATION") Notification.Builder(this)
        }
        val open = Intent(this, MainActivity::class.java).putExtra(MainActivity.EXTRA_RECEIVE, true)
        builder.setSmallIcon(R.drawable.ic_cast)
            .setContentTitle(soundTitle(state))
            .setContentIntent(PendingIntent.getActivity(this, 1, open, PendingIntent.FLAG_IMMUTABLE))
            .setOngoing(true)
        if (!state.lost) builder.addAction(button(if (state.paused) "Resume" else "Pause", ACTION_PAUSE))
        return builder.addAction(button("Stop", ACTION_STOP)).build()
    }

    private fun button(label: String, action: String): Notification.Action {
        val intent = Intent(this, SoundService::class.java).setAction(action)
        val press = PendingIntent.getService(this, 0, intent, PendingIntent.FLAG_IMMUTABLE)
        return Notification.Action.Builder(null, label, press).build()
    }

    companion object {
        private const val ID = 2
        private const val CHANNEL = "sound"
        private const val ACTION_STOP = "stop"
        private const val ACTION_PAUSE = "pause"
        private const val LINGER_MS = 10_000L

        fun soundTitle(state: ReceiverState) = when {
            state.lost -> "Waiting for ${state.sender}"
            state.paused -> "Sound from ${state.sender} is paused"
            else -> "Playing sound from ${state.sender ?: "another device"}"
        }

        suspend fun startWhenNeeded(context: Context, receiver: Receiver) {
            receiver.state.map { it.playsSound }.distinctUntilChanged().collect { plays ->
                if (!plays) return@collect
                val intent = Intent(context, SoundService::class.java)
                // Android refuses this while the app is in the background. The sound may then stop after a while.
                runCatching {
                    if (Build.VERSION.SDK_INT >= 26) context.startForegroundService(intent) else context.startService(intent)
                }.onFailure { Log.w("Screencast", "Could not keep playing in the background", it) }
            }
        }
    }
}
