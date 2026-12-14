package aether.client.desktop

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.VpnService
import android.os.Build
import android.os.ParcelFileDescriptor
import androidx.core.app.NotificationCompat

/**
 * The system VPN.
 *
 * Android hands this service a tun descriptor after the person grants consent. Every packet
 * that reaches it belongs to some other app on the device; the Rust bridge terminates each
 * TCP and UDP flow and dials it through the engine's loopback SOCKS5 listener. Aether's own
 * sockets are excluded with [Builder.addDisallowedApplication], otherwise they would be
 * captured too and the tunnel would feed itself.
 */
class AetherVpnService : VpnService() {
    private var tunnel: ParcelFileDescriptor? = null
    private var socksPort = 1819
    private var established = false

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        socksPort = intent?.getIntExtra(AetherVpn.EXTRA_SOCKS_PORT, socksPort) ?: socksPort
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

        tunnel = descriptor
        val started = AetherVpnNative.startTun(descriptor.fd, MTU, socksPort)
        if (!started) {
            closeTunnel()
        }
        return started
    }

    override fun onRevoke() {
        // Another VPN took over. The descriptor is already gone by the time this arrives.
        established = false
        AetherVpnNative.stopTun()
        closeTunnel()
        stopSelf()
        super.onRevoke()
    }

    override fun onDestroy() {
        established = false
        AetherVpnNative.stopTun()
        closeTunnel()
        stopForegroundCompat()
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

        val notification = NotificationCompat.Builder(this, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_aether_vpn)
            .setContentTitle("Aether")
            .setContentText("Carrying this device's traffic through the tunnel")
            .setContentIntent(open)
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

    private companion object {
        const val CHANNEL_ID = "aether.tunnel"
        const val NOTIFICATION_ID = 0xae7e

        const val MTU = 1500
        const val IPV4_ADDRESS = "10.111.0.2"
        const val IPV6_ADDRESS = "fd00:1111:2222::2"
        const val DNS_V4 = "1.1.1.1"
        const val DNS_V6 = "2606:4700:4700::1111"
    }
}
