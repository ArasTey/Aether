package aether.client.desktop

import android.content.Intent
import android.content.res.ColorStateList
import android.os.Bundle
import android.text.format.DateUtils
import android.view.View
import android.widget.Button
import android.widget.TextView
import androidx.appcompat.app.AppCompatActivity
import androidx.core.content.ContextCompat

/**
 * The tile's popup.
 *
 * The system opens it from the tile dialog's settings button (`QS_TILE_PREFERENCES`), and
 * the tile itself opens it when the tunnel is already up, so the connected state has a
 * useful summary and a way out without aiming at the small tile again.
 *
 * Connect and Open hand the request to the interface, which owns the engine. Disconnect can
 * act here directly because the VpnService is in this process and stopping it closes the tun
 * descriptor, which is what makes Android tear the VPN down.
 */
class AetherTileDialog : AppCompatActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setFinishOnTouchOutside(true)
        setContentView(R.layout.aether_tile_dialog)

        findViewById<Button>(R.id.quick_open).setOnClickListener {
            startActivity(
                Intent(this, MainActivity::class.java).apply {
                    addFlags(
                        Intent.FLAG_ACTIVITY_NEW_TASK or
                            Intent.FLAG_ACTIVITY_CLEAR_TOP or
                            Intent.FLAG_ACTIVITY_SINGLE_TOP,
                    )
                },
            )
            finish()
        }
        findViewById<Button>(R.id.quick_close).setOnClickListener { finish() }
        render()
    }

    override fun onResume() {
        super.onResume()
        // The tunnel may have changed while the popup was in the background.
        render()
    }

    private fun render() {
        val service = AetherVpnService.current()
        val up = service?.isUp == true

        findViewById<TextView>(R.id.quick_status).text = getString(
            if (up) R.string.aether_quick_connected else R.string.aether_quick_disconnected,
        )
        findViewById<TextView>(R.id.quick_detail).setText(
            if (up) R.string.aether_quick_detail_connected else R.string.aether_quick_detail_disconnected,
        )
        findViewById<TextView>(R.id.quick_uptime).text = if (up) {
            DateUtils.formatElapsedTime((service?.connectedForMs ?: 0L) / 1000)
        } else {
            getString(R.string.aether_quick_uptime_none)
        }
        // The interface's lamp: green only while traffic is really moving, and the
        // graphite rule colour otherwise.
        findViewById<View>(R.id.quick_lamp).backgroundTintList = ColorStateList.valueOf(
            ContextCompat.getColor(this, if (up) R.color.aether_ok else R.color.aether_rule_strong),
        )

        findViewById<Button>(R.id.quick_primary).apply {
            text = getString(
                if (up) R.string.aether_quick_disconnect else R.string.aether_quick_connect,
            )
            setOnClickListener {
                if (up) {
                    AetherVpn.stop(this@AetherTileDialog)
                    AetherTileService.refresh(this@AetherTileDialog)
                } else {
                    AetherQuickActions.connect(this@AetherTileDialog)
                }
                finish()
            }
        }
    }
}
