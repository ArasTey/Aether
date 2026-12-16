package aether.client.desktop

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.net.VpnService
import androidx.core.content.ContextCompat

/**
 * Consent and service control, called from Rust over JNI.
 *
 * [start] is deliberately idempotent: it reports whether the tunnel is now starting, and
 * returns false while the system's "allow VPN" dialog is still up. The native side keeps
 * asking, so the person can take as long as they like on the prompt.
 */
object AetherVpn {
    const val EXTRA_SOCKS_PORT = "aether.socksPort"

    /** The system consent dialog is started for a result so a denial is noticed at once. */
    internal const val REQUEST_VPN = 0xae70

    /** Set while the consent dialog is on screen, so it is not shown twice. */
    private var consentRequested = false

    @JvmStatic
    fun start(context: Context, socksPort: Int): Boolean {
        // The foreground notification is where Disconnect lives while the app is away, so
        // ask for notification permission before the VPN consent prompt. Waiting here
        // sequences the two system dialogs instead of stacking them.
        val visible = MainActivity.current
        if (visible != null && AetherNotifications.requestIfNeeded(visible)) {
            return false
        }

        val consent = try {
            VpnService.prepare(context)
        } catch (error: Exception) {
            null
        }

        if (consent != null) {
            if (!consentRequested) {
                consentRequested = true
                // The calling context is the application one, and a VPN prompt started from
                // it with FLAG_ACTIVITY_NEW_TASK is left behind the app on Android 14. The
                // visible activity is the only place the system puts it in front, and it
                // also delivers the denial to [onConsentResult].
                val host = MainActivity.current ?: context as? Activity
                try {
                    if (host != null) {
                        host.startActivityForResult(consent, REQUEST_VPN)
                    } else {
                        consent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                        context.startActivity(consent)
                    }
                } catch (error: Exception) {
                    consentRequested = false
                }
            }
            return false
        }

        consentRequested = false
        val intent = Intent(context, AetherVpnService::class.java)
            .putExtra(EXTRA_SOCKS_PORT, socksPort)
        return try {
            ContextCompat.startForegroundService(context, intent)
            true
        } catch (error: Exception) {
            AetherVpnNative.tunFailed("Android would not start the VPN service: ${error.message}")
            false
        }
    }

    /** Called from `MainActivity` when the consent dialog closes. */
    @JvmStatic
    fun onConsentResult(resultCode: Int) {
        consentRequested = false
        if (resultCode != Activity.RESULT_OK) {
            AetherVpnNative.tunFailed(
                "The VPN permission was denied. Press Start and allow the request.",
            )
        }
    }

    @JvmStatic
    fun stop(context: Context) {
        // The system keeps the service bound while the tunnel is up, so `stopService` only
        // clears its started flag and `onDestroy` (which closes the descriptor) never runs.
        // Ask the running instance to tear the VPN down itself, and keep `stopService` as the
        // fallback for a service that is not there.
        val service = AetherVpnService.current()
        if (service != null) {
            try {
                service.requestStop()
                return
            } catch (error: Exception) {
                AetherVpnNative.tunFailed("The VPN service could not be stopped: ${error.message}")
            }
        }
        try {
            context.stopService(Intent(context, AetherVpnService::class.java))
        } catch (error: Exception) {
            AetherVpnNative.tunFailed("The VPN service could not be stopped: ${error.message}")
        }
    }

    /** The engine looks for its optional `pt/` transports relative to this folder. */
    @JvmStatic
    fun nativeLibDir(context: Context): String = context.applicationInfo.nativeLibraryDir
}
