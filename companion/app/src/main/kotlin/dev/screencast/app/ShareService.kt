package dev.screencast.app

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.ClipData
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.Uri
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import android.util.Log
import kotlinx.coroutines.MainScope
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch

/** Keeps sending and receiving while other apps are open. The files can be read for as long as it runs. */
class ShareService : Service() {
    private val scope = MainScope()
    private val awake by lazy {
        getSystemService(PowerManager::class.java).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "screencast:sharing")
    }

    /** The ones that it has seen running, to tell the user if they fail. */
    private val running = mutableSetOf<String>()
    private var lastStart = 0

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        val notification = notification(emptyList())
        if (Build.VERSION.SDK_INT >= 29) startForeground(ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC)
        else startForeground(ID, notification)
        awake.acquire(MAX_AWAKE_MS)
        Sharing.hold(this)
        scope.launch {
            Sharing.items.map { all -> all.filter { !it.status.isFinal && it.status != Status.Asking } }
                .distinctUntilChanged().collectLatest { active ->
                    tellFailed(active)
                    if (active.any { it.status != Status.Paused || !it.incoming }) {
                        show(ID, notification(active))
                        return@collectLatest
                    }
                    // The sender may still come back.
                    delay(if (active.isEmpty()) LINGER_MS else WAIT_MS)
                    stopSelf(lastStart) // Does nothing if it was just started again.
                }
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        lastStart = startId
        when (intent?.action) {
            ACTION_CANCEL -> Sharing.items.value.filter { !it.status.isFinal }.forEach { Sharing.cancel(it.id) }
            ACTION_SEND -> send(intent)
        }
        return START_NOT_STICKY
    }

    private fun send(intent: Intent) {
        val to = PairingStore(this).device(intent.getStringExtra(EXTRA_TO).orEmpty()) ?: return
        intent.getStringExtra(EXTRA_TEXT)?.let { Sharing.send(this, to, text = it) }
        val uris = intent.clipData?.let { clip -> (0 until clip.itemCount).mapNotNull { clip.getItemAt(it).uri } }.orEmpty()
        if (uris.isEmpty()) return
        val leaveOut = settings(this).getBoolean(SharedFiles.LEAVE_OUT, false)
        val app = applicationContext
        var made: String? = null
        Sharing.send(
            app, to,
            files = { id ->
                made = id
                SharedFiles.prepare(app, id, uris, leaveOut)
            },
            onEnd = { made?.let { SharedFiles.tidy(app, it) } },
        )
    }

    /** From Android 15, a service like this may only run for some hours a day. */
    override fun onTimeout(startId: Int, fgsType: Int) {
        Sharing.items.value.filter { !it.status.isFinal }.forEach { Sharing.cancel(it.id) }
        stopSelf()
    }

    override fun onDestroy() {
        scope.cancel()
        if (awake.isHeld) awake.release()
        Sharing.release()
        super.onDestroy()
    }

    private fun tellFailed(active: List<ShareItem>) {
        val now = active.map { it.id }.toSet()
        Sharing.items.value.filter { it.id in running - now && it.status == Status.Failed }.forEach {
            val builder = builder().setContentTitle(if (it.incoming) "Not received: ${it.title}" else "Not sent: ${it.title}")
                .setContentText(it.reason).setStyle(Notification.BigTextStyle().bigText(it.reason)).setAutoCancel(true)
            show(it.id.hashCode(), builder.build())
        }
        running.clear()
        running += now
    }

    private fun show(id: Int, notification: Notification) =
        getSystemService(NotificationManager::class.java).notify(id, notification)

    private fun builder(): Notification.Builder {
        val builder = if (Build.VERSION.SDK_INT >= 26) {
            getSystemService(NotificationManager::class.java).createNotificationChannel(
                NotificationChannel(CHANNEL, "Text and files", NotificationManager.IMPORTANCE_LOW)
            )
            Notification.Builder(this, CHANNEL)
        } else {
            @Suppress("DEPRECATION") Notification.Builder(this)
        }
        val open = Intent(this, MainActivity::class.java).putExtra(MainActivity.EXTRA_SHARING, true)
        return builder.setSmallIcon(R.drawable.ic_send)
            .setContentIntent(PendingIntent.getActivity(this, 2, open, PendingIntent.FLAG_IMMUTABLE))
    }

    private fun notification(active: List<ShareItem>): Notification {
        val cancel = PendingIntent.getService(
            this, 0, Intent(this, ShareService::class.java).setAction(ACTION_CANCEL), PendingIntent.FLAG_IMMUTABLE,
        )
        val title = when (active.size) {
            0 -> "Getting ready"
            1 -> active[0].let { if (it.incoming) "Receiving ${it.title}" else "Sending ${it.title}" }
            else -> "${active.size} things on their way"
        }
        val (size, done) = active.sumOf { it.size } to active.sumOf { it.done }
        return builder().setContentTitle(title)
            .setContentText(active.singleOrNull()?.let(::describe))
            .setProgress(1000, if (size > 0) (done * 1000 / size).toInt() else 0, size == 0L)
            .setOngoing(true).setOnlyAlertOnce(true)
            .addAction(Notification.Action.Builder(null, "Cancel", cancel).build())
            .build()
    }

    companion object {
        private const val ID = 3
        private const val CHANNEL = "sharing"
        private const val ACTION_CANCEL = "cancel"
        private const val ACTION_SEND = "send"
        private const val EXTRA_TO = "to"
        private const val EXTRA_TEXT = "text"
        private const val LINGER_MS = 2_000L
        private const val WAIT_MS = 60_000L
        private const val MAX_AWAKE_MS = 6 * 60 * 60_000L

        fun start(context: Context) = start(context, Intent(context, ShareService::class.java))

        private fun start(context: Context, intent: Intent) {
            // Android refuses this while the app is in the background. What is going on may then stop after a while.
            runCatching {
                if (Build.VERSION.SDK_INT >= 26) context.startForegroundService(intent) else context.startService(intent)
            }.onFailure { Log.w("Screencast", "Could not go on in the background", it) }
        }

        fun send(context: Context, to: KnownDevice, text: String?, files: List<Uri>) {
            val intent = Intent(context, ShareService::class.java).setAction(ACTION_SEND).putExtra(EXTRA_TO, to.id)
            text?.let { intent.putExtra(EXTRA_TEXT, it) }
            if (files.isNotEmpty()) {
                // Lets the service read them too.
                intent.clipData = ClipData.newRawUri(null, files[0]).apply {
                    files.drop(1).forEach { addItem(ClipData.Item(it)) }
                }
                intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            }
            start(context, intent)
        }

        /** How it's going, in a few words. */
        fun describe(item: ShareItem): String = when (item.status) {
            Status.Starting -> if (item.incoming) "Starting" else "Connecting to ${item.deviceName}"
            Status.Waiting -> "Waiting for ${item.deviceName} to accept"
            Status.Asking -> "${item.deviceName} wants to send this"
            Status.Moving -> if (item.incoming) "From ${item.deviceName}" else "To ${item.deviceName}"
            Status.Paused -> "Waiting for ${item.deviceName} to be back"
            Status.Done -> if (item.incoming) "From ${item.deviceName}" else "Sent to ${item.deviceName}"
            Status.Failed -> item.reason
            Status.Cancelled -> "Cancelled"
        }
    }
}
