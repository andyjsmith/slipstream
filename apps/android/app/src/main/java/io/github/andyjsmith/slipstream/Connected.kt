package io.github.andyjsmith.slipstream

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder

/**
 * Keeps the app running while a desktop is open and another app is in front, such as the one to choose files with. The system
 * would freeze it within seconds otherwise, and the host would take the connection for broken.
 */
class Connected : Service() {
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, id: Int): Int {
        getSystemService(NotificationManager::class.java).createNotificationChannel(NotificationChannel("connected", "Open connection", NotificationManager.IMPORTANCE_LOW))
        val open = PendingIntent.getActivity(this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE)
        val about = Notification.Builder(this, "connected").setSmallIcon(R.drawable.ic_connected).setOngoing(true).setContentIntent(open)
            .setContentTitle("Connected to ${intent?.getStringExtra("name") ?: "a desktop"}").build()
        // The system may refuse, which costs no more than what is said above.
        runCatching {
            if (Build.VERSION.SDK_INT >= 29) startForeground(1, about, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK) else startForeground(1, about)
        }.onFailure { stopSelf() }
        return START_NOT_STICKY
    }

    companion object {
        fun start(context: Context, name: String) {
            runCatching { context.startForegroundService(Intent(context, Connected::class.java).putExtra("name", name)) }
        }

        fun stop(context: Context) {
            context.stopService(Intent(context, Connected::class.java))
        }
    }
}
