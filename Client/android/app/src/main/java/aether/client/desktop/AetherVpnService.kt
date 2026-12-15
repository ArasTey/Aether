package aether.client.desktop

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.VpnService
import android.os.Build
import android.os.ParcelFileDescriptor
import android.os.SystemClock
import androidx.core.app.NotificationCompat

/**
 * The system VPN.
 *
 * Android hands this service a tun descriptor after the person grants consent. Every packet
 * that reaches it belongs to some other app on the device; the Rust bridge terminates each
 * TCP and UDP flow and dials it through the engine's loopback SOCKS5 listener. Aether's own
 * sockets are excluded with [Builder.addDisallowedApplication], otherwise they would be
 * captured too and the tunnel would feed itself.
 *
 * While the tunnel is up the system keeps this service bound, so `stopService` alone only
 * clears its started flag; `onDestroy` is not called until the binding is gone. The VPN is
 * torn down only by closing the tun descriptor, and that has to happen on the stop path.
 * [requestStop] does it explicitly, which is what Stop and the notification reach.
 */
class AetherVpnService : VpnService() {
    private var tunnel: ParcelFileDescriptor? = null
    private var socksPort = 1819
    private var established = false

    /** The descriptor is closed and the service is going away; nothing may start again. */
    @Volatile
    private var stopped = false

    /** The bridge accepted the descriptor, so the system VPN is really carrying traffic. */
    @Volatile
    private var tunnelled = false

    /** `elapsedRealtime` when the bridge came up, for the tile popup's uptime. */
    @Volatile
    private var upSince = 0L

    /** True only while the tun descriptor is open and the bridge is running. */
    val isUp: Boolean
        get() = tunnelled && !stopped

    /** How long the tunnel has been up, in milliseconds; zero when it is not. */
    val connectedForMs: Long
        get() = if (isUp && upSince > 0L) SystemClock.elapsedRealtime() - upSince else 0L

    override fun onCreate() {
        active = this
        super.onCreate()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        // The notification's Stop action arrives as a start with this action; tear the VPN
        // down without waiting for the activity. Checked before the start handling below,
        // because a stop intent carries no port.
        if (intent?.action == ACTION_STOP) {
            requestStop()
            return START_NOT_STICKY
        }

        // Our own start always carries the port. A start that arrives after an explicit stop
        // is a new session and clears the flag; anything else is left stopped.
        val fresh = intent?.hasExtra(AetherVpn.EXTRA_SOCKS_PORT) == true
        if (fresh) {
            stopped = false
            socksPort = intent?.getIntExtra(AetherVpn.EXTRA_SOCKS_PORT, socksPort) ?: socksPort
        }
        if (stopped) {
            stopSelf()
            return START_NOT_STICKY
        }

        startInForeground()

        if (!established) {
            established = establish()
        }
        return START_NOT_STICKY
    }

    private fun establish(): Boolean {
        val builder = Builder()
            .setSession("Aether")
            .setMtu(MTU)
            .addAddress(IPV4_ADDRESS, 32)
            .addAddress(IPV6_ADDRESS, 128)
            .addRoute("0.0.0.0", 0)
            .addRoute("::", 0)
            .addDnsServer(DNS_V4)
            .addDnsServer(DNS_V6)
            .setBlocking(true)

        try {
            builder.addDisallowedApplication(packageName)
        } catch (error: Exception) {
            // Older OEM builds can reject this before the package is fully installed.
            AetherVpnNative.tunFailed("Aether is not excluded from its own tunnel: ${error.message}")
        }

        val descriptor = try {
            builder.establish()
        } catch (error: Exception) {
            AetherVpnNative.tunFailed("Android refused to create the VPN interface: ${error.message}")
            return false
        }
        if (descriptor == null) {
            AetherVpnNative.tunFailed("Android refused to create the VPN interface.")
            return false
        }

        // Stop can arrive while the system's dialog or `establish` is still in flight. The
        // descriptor that came back is then ours to close, and must not be left up.
        if (stopped) {
            try {
                descriptor.close()
            } catch (error: Exception) {
                // Already gone.
            }
            return false
        }

        tunnel = descriptor
        val started = AetherVpnNative.startTun(descriptor.fd, MTU, socksPort)
        if (!started) {
            closeTunnel()
            AetherTileService.refresh(this)
            return false
        }

        tunnelled = true
        upSince = SystemClock.elapsedRealtime()
        AetherTileService.refresh(this)
        return true
    }

    /**
     * Stops the bridge, then closes the tun descriptor, which is what makes the system tear
     * the VPN down and release its binding, and finally leaves the foreground.
     * Safe to call more than once and from any thread.
     */
    @Synchronized
    fun requestStop() {
        if (stopped) {
            return
        }
        stopped = true
        established = false
        tunnelled = false
        upSince = 0L

        // Stop the bridge first so it cannot report an error for the descriptor that is about
        // to close. Closing the descriptor is the part `onDestroy` used to own; doing it here
        // means a service the system keeps bound still disconnects when Stop is pressed.
        AetherVpnNative.stopTun()
        closeTunnel()
        stopForegroundCompat()
        AetherTileService.refresh(this)
        stopSelf()
    }

    override fun onRevoke() {
        // Another VPN took over or the permission was withdrawn. The descriptor is already
        // gone by the time this arrives, but the service and the bridge still have to go.
        requestStop()
        super.onRevoke()
    }

    override fun onDestroy() {
        requestStop()
        if (active === this) {
            active = null
        }
        super.onDestroy()
    }

    private fun closeTunnel() {
        try {
            tunnel?.close()
        } catch (error: Exception) {
            // Already closed by the system.
        }
        tunnel = null
    }

    private fun startInForeground() {
        val manager = getSystemService(NotificationManager::class.java)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val channel = NotificationChannel(
                CHANNEL_ID,
                "Tunnel",
                NotificationManager.IMPORTANCE_LOW,
            )
            channel.setShowBadge(false)
            channel.lockscreenVisibility = android.app.Notification.VISIBILITY_SECRET
            manager.createNotificationChannel(channel)
        }

        val open = PendingIntent.getActivity(
            this,
            0,
            Intent(this, MainActivity::class.java),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        val stop = PendingIntent.getService(
            this,
            1,
            Intent(this, AetherVpnService::class.java).setAction(ACTION_STOP),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        val notification = NotificationCompat.Builder(this, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_aether_vpn)
            .setContentTitle("Aether")
            .setContentText("Carrying this device's traffic through the tunnel")
            .setContentIntent(open)
            .addAction(0, "Stop", stop)
            .setOngoing(true)
            .setPriority(NotificationCompat.PRIORITY_LOW)
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
            .build()

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            startForeground(NOTIFICATION_ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE)
        } else {
            startForeground(NOTIFICATION_ID, notification)
        }
    }

    private fun stopForegroundCompat() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
            stopForeground(STOP_FOREGROUND_REMOVE)
        } else {
            @Suppress("DEPRECATION")
            stopForeground(true)
        }
    }

    companion object {
        /** The running instance, so Stop reaches the service the system keeps bound. */
        @Volatile
        private var active: AetherVpnService? = null

        fun current(): AetherVpnService? = active

        /** Sent by the notification's Stop action. */
        const val ACTION_STOP = "aether.action.STOP"

        private const val CHANNEL_ID = "aether.tunnel"
        private const val NOTIFICATION_ID = 0xae7e

        private const val MTU = 1500
        private const val IPV4_ADDRESS = "10.111.0.2"
        private const val IPV6_ADDRESS = "fd00:1111:2222::2"
        private const val DNS_V4 = "1.1.1.1"
        private const val DNS_V6 = "2606:4700:4700::1111"
    }
}
