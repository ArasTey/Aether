package aether.client.desktop

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.VpnService
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.os.SystemClock
import android.text.format.DateUtils
import android.widget.RemoteViews
import androidx.core.app.NotificationCompat
import androidx.core.content.ContextCompat
import java.util.Locale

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
    private var routingMode = AetherVpn.ROUTING_ALL
    private var routingPackages: List<String> = emptyList()

    /** The descriptor is closed and the service is going away; nothing may start again. */
    @Volatile
    private var stopped = false

    /** The bridge accepted the descriptor, so the system VPN is really carrying traffic. */
    @Volatile
    private var tunnelled = false

    /** `elapsedRealtime` when the bridge came up, for the readouts' uptime. */
    @Volatile
    private var upSince = 0L

    /** Drives the notification's live readout; it runs only while the tunnel is up. */
    private val handler = Handler(Looper.getMainLooper())

    @Volatile
    private var ticker: Runnable? = null

    /** The foreground notification's current id: the quiet one first, the popup once up. */
    private var notificationId = CONNECTING_ID

    /**
     * The engine has found a route and its SOCKS5 listener answers. The descriptor is up
     * earlier, so the readout and the popup wait for this, exactly as the Run screen does.
     */
    @Volatile
    private var engineReady = false

    /** Counters from the previous sample, and the rates between the two. */
    private var lastUp = 0L
    private var lastDown = 0L
    private var lastAt = 0L
    private var upRate = 0L
    private var downRate = 0L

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
            engineReady = false
            notificationId = CONNECTING_ID
            socksPort = intent?.getIntExtra(AetherVpn.EXTRA_SOCKS_PORT, socksPort) ?: socksPort
            routingMode = intent?.getStringExtra(AetherVpn.EXTRA_ROUTING_MODE) ?: AetherVpn.ROUTING_ALL
            routingPackages = intent
                ?.getStringArrayExtra(AetherVpn.EXTRA_ROUTING_PACKAGES)
                ?.toList()
                ?: emptyList()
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
            .addRoute("0.0.0.0", 0)
            // Keep IPv6 inside the tunnel so nothing leaks around it, but the engine's
            // SOCKS bridge only dials IPv4. Advertising an IPv6 address or IPv6 resolver
            // made Android send AAAA traffic (and Private DNS) to a family that then
            // failed; IPv4-only inside the VPN lets apps fall back immediately.
            .addRoute("::", 0)
            .addDnsServer(DNS_V4)
            .setBlocking(true)

        if (!applyRouting(builder)) {
            return false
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
        // The quiet "Connecting" notification is already posted. The engine reports when its
        // listener really answers; the popup waits for that, so it never claims a route the
        // Run screen has not claimed yet.
        if (engineReady) {
            promoteToConnected()
        }
        return true
    }

    /**
     * Applies the per-app split-tunnel choice. "only" uses VpnService's allowlist and
     * deliberately never calls addDisallowedApplication (Android rejects mixing the two);
     * excluding Aether itself keeps the engine's own sockets out of the tunnel. The other
     * modes start from all apps and disallow Aether plus any selected packages, which then
     * leave directly and may use Aether's loopback SOCKS5 listener as their proxy instead.
     */
    private fun applyRouting(builder: Builder): Boolean {
        if (routingMode == AetherVpn.ROUTING_ONLY) {
            var added = 0
            for (pkg in routingPackages) {
                if (pkg == packageName || !isInstalled(pkg)) continue
                try {
                    builder.addAllowedApplication(pkg)
                    added += 1
                } catch (error: Exception) {
                    // The app disappeared between the list and Start; leave it out rather
                    // than losing the whole tunnel.
                }
            }
            if (added == 0) {
                AetherVpnNative.tunFailed(
                    "None of the selected apps are installed anymore. Pick the apps again.",
                )
                return false
            }
            return true
        }

        try {
            builder.addDisallowedApplication(packageName)
        } catch (error: Exception) {
            // Older OEM builds can reject this before the package is fully installed.
            AetherVpnNative.tunFailed("Aether is not excluded from its own tunnel: ${error.message}")
            return false
        }
        if (routingMode == AetherVpn.ROUTING_EXCEPT) {
            for (pkg in routingPackages) {
                if (pkg == packageName || !isInstalled(pkg)) continue
                try {
                    builder.addDisallowedApplication(pkg)
                } catch (error: Exception) {
                    // A package removed since it was selected cannot be captured anyway.
                }
            }
        }
        return true
    }

    private fun isInstalled(pkg: String): Boolean = try {
        packageManager.getApplicationInfo(pkg, 0)
        true
    } catch (error: Exception) {
        false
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
        engineReady = false
        upSince = 0L
        stopStats()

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
        ensureChannels()

        // There is nothing to pop for while the engine is still discovering a route, so the
        // foreground notification starts on the quiet channel. `promoteToConnected` replaces
        // it with the alerting one once the engine reports a working route.
        notificationId = if (engineReady) CONNECTED_ID else CONNECTING_ID
        postForeground(notificationId, buildNotification())
    }

    private fun postForeground(id: Int, notification: Notification) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            startForeground(id, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE)
        } else {
            startForeground(id, notification)
        }
    }

    /**
     * Moves the foreground notification to the popup channel. A new id is used because the
     * channel of a posted notification cannot be changed; Android removes the notification
     * for the previous id when the service switches to a new one.
     */
    @Synchronized
    private fun promoteToConnected() {
        if (stopped || !tunnelled) return
        val promoted = notificationId != CONNECTED_ID
        if (promoted) {
            val previous = notificationId
            notificationId = CONNECTED_ID
            postForeground(CONNECTED_ID, buildNotification())
            // Some builds keep the old notification when only the id changes. It has no job
            // any more once the popup is posted.
            getSystemService(NotificationManager::class.java)?.cancel(previous)
        }
        if (promoted || ticker == null) {
            startStats()
        }
    }

    /** Told by Rust that the engine has a route; the popup waits for this. */
    internal fun onEngineConnected() {
        // The JNI call runs on a Rust thread; the notification and the handler belong to main.
        handler.post { markEngineConnected() }
    }

    @Synchronized
    private fun markEngineConnected() {
        if (stopped || engineReady) return
        engineReady = true
        promoteToConnected()
    }

    /**
     * The notification is the interface in the shade: the same Down/Up pair, mono counters,
     * status lamp and accent Disconnect button as the Run screen. It is first posted while
     * the tunnel is still "Connecting" and becomes the live readout once the engine has a
     * route.
     */
    private fun buildNotification(): Notification {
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

        val connected = engineReady
        val (up, down) = sample()
        val upText = formatBytes(up)
        val downText = formatBytes(down)

        val views = RemoteViews(packageName, R.layout.aether_notification).apply {
            setTextViewText(
                R.id.notif_status,
                getString(
                    if (connected) R.string.aether_quick_connected else R.string.aether_notif_connecting,
                ),
            )
            setTextViewText(
                R.id.notif_detail,
                if (connected) {
                    getString(
                        R.string.aether_notif_detail_connected,
                        DateUtils.formatElapsedTime(connectedForMs / 1000),
                    )
                } else {
                    getString(R.string.aether_notif_detail_connecting)
                },
            )
            setInt(
                R.id.notif_lamp,
                "setBackgroundColor",
                ContextCompat.getColor(
                    this@AetherVpnService,
                    if (connected) R.color.aether_ok else R.color.aether_rule_strong,
                ),
            )
            setTextViewText(R.id.notif_down_total, downText)
            setTextViewText(
                R.id.notif_down_rate,
                getString(R.string.aether_notif_rate, formatBytes(downRate)),
            )
            setTextViewText(R.id.notif_up_total, upText)
            setTextViewText(
                R.id.notif_up_rate,
                getString(R.string.aether_notif_rate, formatBytes(upRate)),
            )
            setOnClickPendingIntent(R.id.notif_open, open)
            setOnClickPendingIntent(R.id.notif_disconnect, stop)
        }

        // The popup and the collapsed shade have room for one line, so they carry the pair
        // and Disconnect only; the full readout opens when the notification is expanded.
        val compact = RemoteViews(packageName, R.layout.aether_notification_heads_up).apply {
            setTextViewText(
                R.id.notif_hu_status,
                getString(
                    if (connected) R.string.aether_quick_connected else R.string.aether_notif_connecting,
                ),
            )
            setInt(
                R.id.notif_hu_lamp,
                "setBackgroundColor",
                ContextCompat.getColor(
                    this@AetherVpnService,
                    if (connected) R.color.aether_ok else R.color.aether_rule_strong,
                ),
            )
            setTextViewText(
                R.id.notif_hu_pair,
                getString(R.string.aether_notif_summary, downText, upText),
            )
            setOnClickPendingIntent(R.id.notif_hu_disconnect, stop)
        }

        return NotificationCompat.Builder(
            this,
            if (connected) CHANNEL_POPUP else CHANNEL_QUIET,
        )
            .setSmallIcon(R.drawable.ic_aether_vpn)
            .setContentTitle(getString(R.string.aether_notif_content_title))
            .setContentText(getString(R.string.aether_notif_summary, downText, upText))
            .setContentIntent(open)
            .setCustomContentView(compact)
            .setCustomBigContentView(views)
            .setCustomHeadsUpContentView(compact)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            // The popup vibrates once; later counter updates must not. The channel owns the
            // alert on Android 8+, so the quiet channel simply has no sound or vibration.
            .setVibrate(if (connected) VIBRATION else null)
            .setShowWhen(false)
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setCategory(NotificationCompat.CATEGORY_SERVICE)
            .setVisibility(NotificationCompat.VISIBILITY_SECRET)
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
            .build()
    }

    /**
     * Keeps the readout moving while the tunnel is up. Counters are the engine's own, so
     * the notification and the Run screen cannot disagree. The sampled byte totals are
     * differenced over wall time to get the rates shown beside them.
     */
    private fun startStats() {
        stopStats()
        lastUp = 0L
        lastDown = 0L
        lastAt = 0L
        upRate = 0L
        downRate = 0L

        val runnable = object : Runnable {
            override fun run() {
                if (!isUp) {
                    if (ticker === this) ticker = null
                    return
                }
                updateNotification()
                handler.postDelayed(this, STATS_INTERVAL_MS)
            }
        }
        ticker = runnable
        handler.post(runnable)
    }

    private fun stopStats() {
        ticker?.let { handler.removeCallbacks(it) }
        ticker = null
        lastAt = 0L
        upRate = 0L
        downRate = 0L
    }

    private fun updateNotification() {
        val manager = getSystemService(NotificationManager::class.java) ?: return
        manager.notify(notificationId, buildNotification())
    }

    private fun sample(): Pair<Long, Long> {
        val values = try {
            AetherVpnNative.tunStats()
        } catch (error: Throwable) {
            // The native library is gone (or an older one is installed); keep the readout at
            // zero rather than taking the service down.
            null
        }
        val up = values?.getOrNull(0) ?: 0L
        val down = values?.getOrNull(1) ?: 0L
        val at = SystemClock.elapsedRealtime()

        if (isUp && lastAt > 0L) {
            val elapsed = (at - lastAt).coerceAtLeast(1L)
            upRate = ((up - lastUp).coerceAtLeast(0L) * 1000L) / elapsed
            downRate = ((down - lastDown).coerceAtLeast(0L) * 1000L) / elapsed
        } else {
            upRate = 0L
            downRate = 0L
        }
        lastUp = up
        lastDown = down
        lastAt = at
        return up to down
    }

    private fun formatBytes(bytes: Long): String {
        val units = arrayOf("B", "KiB", "MiB", "GiB", "TiB")
        var value = bytes.toDouble()
        var unit = 0
        while (value >= 1024.0 && unit + 1 < units.size) {
            value /= 1024.0
            unit += 1
        }
        return if (unit == 0) {
            "$bytes B"
        } else {
            String.format(Locale.US, "%.1f %s", value, units[unit])
        }
    }

    private fun ensureChannels() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
        val manager = getSystemService(NotificationManager::class.java) ?: return

        // The first builds used one quiet channel, then one silent high channel. Both are
        // replaced by the pair below, and Android remembers deleted settings only for the
        // same id, so new ids start with the intended importance.
        manager.deleteNotificationChannel(LEGACY_CHANNEL_ID)
        manager.deleteNotificationChannel(SILENT_POPUP_CHANNEL_ID)

        val starting = NotificationChannel(
            CHANNEL_QUIET,
            getString(R.string.aether_notif_channel_quiet),
            NotificationManager.IMPORTANCE_LOW,
        ).apply {
            description = getString(R.string.aether_notif_channel_quiet_desc)
            setShowBadge(false)
            lockscreenVisibility = Notification.VISIBILITY_SECRET
        }
        manager.createNotificationChannel(starting)

        val connected = NotificationChannel(
            CHANNEL_POPUP,
            getString(R.string.aether_notif_channel),
            NotificationManager.IMPORTANCE_HIGH,
        ).apply {
            description = getString(R.string.aether_notif_channel_desc)
            setShowBadge(false)
            // High importance is what allows the heads-up popup. A single short vibration
            // is its alert; the notification sound would be far too loud for a connect.
            setSound(null, null)
            enableVibration(true)
            vibrationPattern = VIBRATION
            lockscreenVisibility = Notification.VISIBILITY_SECRET
        }
        manager.createNotificationChannel(connected)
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

        /**
         * Told by Rust, over JNI, that the engine's SOCKS5 listener answers. That is the
         * moment the tunnel is really usable, and therefore the moment worth popping for.
         */
        @JvmStatic
        fun engineConnected() {
            active?.onEngineConnected()
        }

        /** Sent by the notification's Stop action. */
        const val ACTION_STOP = "aether.action.STOP"

        /** The quiet channel older builds posted to; removed once its replacement exists. */
        private const val LEGACY_CHANNEL_ID = "aether.tunnel"

        /** The silent high channel an earlier build posted to; replaced by the pair below. */
        private const val SILENT_POPUP_CHANNEL_ID = "aether.tunnel.activity"

        /** The starting readout, replaced by the popup once the engine has a route. */
        private const val CHANNEL_QUIET = "aether.tunnel.quiet"

        /** High importance, so the connected readout can pop into view. */
        private const val CHANNEL_POPUP = "aether.tunnel.connected"

        /** One short pulse when the popup appears; the counter updates never alert again. */
        private val VIBRATION = longArrayOf(0L, 24L)

        private const val CONNECTING_ID = 0xae7e
        private const val CONNECTED_ID = 0xae80

        /** The engine reports every couple of seconds; matching that keeps the rates honest. */
        private const val STATS_INTERVAL_MS = 2_000L

        private const val MTU = 1500
        private const val IPV4_ADDRESS = "10.111.0.2"
        private const val DNS_V4 = "1.1.1.1"
    }
}
