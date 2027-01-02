package dev.screencast.app

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.util.Log

/** Shows that a computer asks for a picture. Android doesn't let an app open the camera by itself. */
object Asking {
    private const val CHANNEL = "asking"
    private const val GONE_AFTER_MS = 5 * 60_000L

    /** Returns why the user can't be asked, for the user of the computer. */
    fun show(context: Context, computer: String, name: String): String? {
        val manager = context.getSystemService(NotificationManager::class.java)
        val builder = if (Build.VERSION.SDK_INT >= 26) {
            manager.createNotificationChannel(
                NotificationChannel(CHANNEL, "Computers that ask for a picture", NotificationManager.IMPORTANCE_HIGH)
            )
            Notification.Builder(context, CHANNEL).setTimeoutAfter(GONE_AFTER_MS)
        } else {
            @Suppress("DEPRECATION") Notification.Builder(context).setPriority(Notification.PRIORITY_HIGH).setDefaults(Notification.DEFAULT_ALL)
        }
        val silenced = Build.VERSION.SDK_INT >= 26 &&
            manager.getNotificationChannel(CHANNEL)?.importance == NotificationManager.IMPORTANCE_NONE
        if (!manager.areNotificationsEnabled() || silenced) {
            return "${deviceName(context)} doesn't allow notifications from Isaac Utils, so it can't ask for a picture."
        }
        val open = Intent(context, PictureActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            .putExtra(PictureActivity.EXTRA_COMPUTER, computer)
        val press = PendingIntent.getActivity(
            context, id(computer), open, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        manager.notify(id(computer), builder.setSmallIcon(R.drawable.ic_camera)
            .setContentTitle("$name asks for a picture").setContentText("Tap to open the camera.")
            .setContentIntent(press).setAutoCancel(true).build())
        return null
    }

    fun hide(context: Context, computer: String) =
        context.getSystemService(NotificationManager::class.java).cancel(id(computer))

    /** One for each computer, so that asking again doesn't pile up. */
    private fun id(computer: String) = "ask $computer".hashCode()
}

/** Keeps this phone reachable while the app isn't open. Off unless the user turns it on. */
class ListenService : Service() {
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        if (Build.VERSION.SDK_INT >= 29) startForeground(ID, notification(), ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE)
        else startForeground(ID, notification())
        Sharing.hold(this)
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_OFF) setOn(this, false)
        // Android starts it again if it had to make room.
        return if (isOn(this)) START_STICKY else START_NOT_STICKY.also { stopSelf() }
    }

    override fun onDestroy() {
        Sharing.release()
        super.onDestroy()
    }

    private fun notification(): Notification {
        val builder = if (Build.VERSION.SDK_INT >= 26) {
            getSystemService(NotificationManager::class.java).createNotificationChannel(
                NotificationChannel(CHANNEL, "Reachable for computers", NotificationManager.IMPORTANCE_MIN)
            )
            Notification.Builder(this, CHANNEL)
        } else {
            @Suppress("DEPRECATION") Notification.Builder(this).setPriority(Notification.PRIORITY_MIN)
        }
        val open = Intent(this, MainActivity::class.java).putExtra(MainActivity.EXTRA_SHARING, true)
        val off = PendingIntent.getService(
            this, 0, Intent(this, ListenService::class.java).setAction(ACTION_OFF), PendingIntent.FLAG_IMMUTABLE,
        )
        return builder.setSmallIcon(R.drawable.ic_camera)
            .setContentTitle("Computers can ask for a picture")
            .setContentIntent(PendingIntent.getActivity(this, 3, open, PendingIntent.FLAG_IMMUTABLE))
            .addAction(Notification.Action.Builder(null, "Turn off", off).build())
            .setOngoing(true).build()
    }

    companion object {
        private const val ID = 4
        private const val CHANNEL = "listening"
        private const val ACTION_OFF = "off"
        private const val SETTING = "listen"

        fun isOn(context: Context) = settings(context).getBoolean(SETTING, false)

        fun setOn(context: Context, on: Boolean) {
            settings(context).edit().putBoolean(SETTING, on).apply()
            if (on) startIfOn(context) else context.stopService(Intent(context, ListenService::class.java))
        }

        fun startIfOn(context: Context) {
            if (!isOn(context) || isTv(context)) return
            val intent = Intent(context, ListenService::class.java)
            runCatching {
                if (Build.VERSION.SDK_INT >= 26) context.startForegroundService(intent) else context.startService(intent)
            }.onFailure { Log.w("Screencast", "Could not stay reachable", it) }
        }
    }
}

class StartReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action == Intent.ACTION_BOOT_COMPLETED || intent.action == Intent.ACTION_MY_PACKAGE_REPLACED) {
            ListenService.startIfOn(context)
        }
    }
}
