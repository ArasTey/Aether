package aether.client.desktop

import android.Manifest
import android.app.Activity
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat

/**
 * The notification permission.
 *
 * The tunnel notification is the only way to disconnect while the app is not in front, so
 * this is asked for at the moment the tunnel is started, not on first launch. The caller
 * waits while the system dialog is up; a refusal is remembered in the preferences, because
 * the tunnel must still start and nobody should be asked twice.
 */
object AetherNotifications {
    const val REQUEST = 0xae71

    private const val PREFS = "aether.notifications"
    private const val PREF_ASKED = "permission_requested"

    /** True from the request until the system delivers its answer. */
    @Volatile
    private var asking = false

    /**
     * True while the caller should keep waiting: either the dialog is in flight, or this
     * call has just asked the system to show it. False once permission is settled, so the
     * tunnel can start whether it was granted or refused.
     */
    fun requestIfNeeded(activity: Activity): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return false
        if (granted(activity)) return false

        if (asking) return true
        val prefs = activity.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        if (prefs.getBoolean(PREF_ASKED, false)) return false

        prefs.edit().putBoolean(PREF_ASKED, true).apply()
        asking = true
        // `start` reaches this from the Rust thread, and a runtime permission request has to
        // come from the visible activity's main thread.
        activity.runOnUiThread {
            ActivityCompat.requestPermissions(
                activity,
                arrayOf(Manifest.permission.POST_NOTIFICATIONS),
                REQUEST,
            )
        }
        return true
    }

    /** Called by `MainActivity` when the system dialog closes. */
    fun onResult() {
        asking = false
    }

    private fun granted(activity: Activity): Boolean =
        ContextCompat.checkSelfPermission(activity, Manifest.permission.POST_NOTIFICATIONS) ==
            PackageManager.PERMISSION_GRANTED
}
