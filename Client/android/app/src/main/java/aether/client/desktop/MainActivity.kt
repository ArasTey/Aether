package aether.client.desktop

import android.content.Intent
import android.os.Bundle
import android.view.View
import androidx.activity.enableEdgeToEdge
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import kotlin.math.max

/**
 * The web view fills the screen; the system bars are painted over it. The root content view
 * is padded by their insets instead, so the interface is never hidden under the status bar,
 * the navigation bar or a keyboard. The web view's viewport shrinks with it, which is what
 * keeps the fixed bottom navigation above the system bar.
 */
class MainActivity : TauriActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)

        val content = findViewById<View>(android.R.id.content) ?: return
        ViewCompat.setOnApplyWindowInsetsListener(content) { view, insets ->
            val bars = insets.getInsets(
                WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout(),
            )
            val keyboard = insets.getInsets(WindowInsetsCompat.Type.ime()).bottom
            view.setPadding(bars.left, bars.top, bars.right, max(bars.bottom, keyboard))
            insets
        }
    }

    override fun onResume() {
        super.onResume()
        current = this
    }

    override fun onPause() {
        if (current === this) current = null
        super.onPause()
    }

    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        if (requestCode == AetherVpn.REQUEST_VPN) {
            AetherVpn.onConsentResult(resultCode)
        }
        super.onActivityResult(requestCode, resultCode, data)
    }

    companion object {
        /** The visible activity, for the VPN prompt, which only the foreground may raise. */
        internal var current: MainActivity? = null
    }
}
