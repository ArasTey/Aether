package aether.client.desktop

import android.app.Activity
import android.app.PendingIntent
import android.app.StatusBarManager
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.graphics.drawable.Icon
import android.os.Build
import android.service.quicksettings.Tile
import android.service.quicksettings.TileService

/**
 * The Quick Settings tile.
 *
 * It is the connect switch: while the tunnel is down a tap asks the interface to start it,
 * and while it is up a tap opens the small control popup instead of dropping the tunnel by
 * accident. A long press asks the system for the tile dialog, whose settings button opens
 * the same popup; see [AetherTileDialog].
 *
 * The tile is not a `VpnService`, so it cannot carry traffic on its own. It hands the
 * request to the interface, which owns the engine and the settings. That is also why the
 * activity is brought forward: the first connect has to show the system's VPN consent
 * prompt, and that can only come from a foreground activity.
 */
class AetherTileService : TileService() {
    override fun onStartListening() {
        super.onStartListening()
        paint()
    }

    override fun onClick() {
        // A tile can be tapped from the lock screen. Consent and the activity both need an
        // unlocked device, so ask for that first.
        if (isLocked) {
            unlockAndRun { act() }
        } else {
            act()
        }
    }

    private fun act() {
        if (AetherVpnService.current()?.isUp == true) {
            launch(Intent(this, AetherTileDialog::class.java))
            return
        }

        AetherQuickActions.set(AetherQuickActions.CONNECT)
        launch(Intent(this, MainActivity::class.java))
    }

    private fun launch(intent: Intent) {
        intent.addFlags(
            Intent.FLAG_ACTIVITY_NEW_TASK or
                Intent.FLAG_ACTIVITY_CLEAR_TOP or
                Intent.FLAG_ACTIVITY_SINGLE_TOP,
        )
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
                // Android 14 refuses the Intent form when an app targets 34 or newer.
                val pending = PendingIntent.getActivity(
                    this,
                    REQUEST_OPEN,
                    intent,
                    PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
                )
                startActivityAndCollapse(pending)
            } else {
                @Suppress("DEPRECATION")
                startActivityAndCollapse(intent)
            }
        } catch (error: Exception) {
            // A collapsed shade or a locked device can reject the transition; opening the
            // activity directly still gives the person the connect path.
            try {
                startActivity(intent)
            } catch (ignored: Exception) {
                // Nothing else can be done from here.
            }
        }
    }

    private fun paint() {
        val tile = qsTile ?: return
        val up = AetherVpnService.current()?.isUp == true
        tile.state = if (up) Tile.STATE_ACTIVE else Tile.STATE_INACTIVE
        tile.label = getString(R.string.aether_tile_label)
        tile.subtitle = getString(
            if (up) R.string.aether_quick_connected else R.string.aether_quick_connect,
        )
        tile.contentDescription = getString(
            if (up) R.string.aether_tile_a11y_connected else R.string.aether_tile_a11y_connect,
        )
        tile.icon = Icon.createWithResource(this, R.drawable.ic_aether_vpn)
        tile.updateTile()
    }

    companion object {
        private const val REQUEST_OPEN = 0xae7f
        private const val PREFS = "aether.quick_settings"
        private const val PREF_ASKED = "tile_requested"

        /** Asks the system to let the tile repaint after the tunnel changed state. */
        fun refresh(context: Context) {
            try {
                TileService.requestListeningState(
                    context,
                    ComponentName(context, AetherTileService::class.java),
                )
            } catch (error: Exception) {
                // The tile is not available on this device or is not listening yet.
            }
        }

        /**
         * Offers the tile to the Quick Settings panel once, on Android 13 and newer. The
         * system owns the prompt and may refuse when a status bar is not available, so this
         * is best effort and never repeats after the person answers.
         */
        fun requestAdd(activity: Activity) {
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return

            val prefs = activity.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
            if (prefs.getBoolean(PREF_ASKED, false)) return

            val manager = activity.getSystemService(StatusBarManager::class.java) ?: return
            prefs.edit().putBoolean(PREF_ASKED, true).apply()

            try {
                manager.requestAddTileService(
                    ComponentName(activity, AetherTileService::class.java),
                    activity.getString(R.string.aether_tile_label),
                    Icon.createWithResource(activity, R.drawable.ic_aether_vpn),
                    activity.mainExecutor,
                ) { result ->
                    // These two mean the request never reached the panel; allow another try.
                    if (
                        result == StatusBarManager.TILE_ADD_REQUEST_ERROR_APP_NOT_IN_FOREGROUND ||
                        result == StatusBarManager.TILE_ADD_REQUEST_ERROR_REQUEST_IN_PROGRESS
                    ) {
                        prefs.edit().putBoolean(PREF_ASKED, false).apply()
                    }
                }
            } catch (error: Exception) {
                prefs.edit().putBoolean(PREF_ASKED, false).apply()
            }
        }
    }
}
