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

        val content = findViewById<View>(android.R.id.content)
        if (content != null) {
            ViewCompat.setOnApplyWindowInsetsListener(content) { view, insets ->
                val bars = insets.getInsets(
                    WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout(),
                )
                val keyboard = insets.getInsets(WindowInsetsCompat.Type.ime()).bottom
                view.setPadding(bars.left, bars.top, bars.right, max(bars.bottom, keyboard))
                insets
            }
        }

        takeQuickAction()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        takeQuickAction()
    }

    override fun onResume() {
        super.onResume()
        current = this
        // A cold start can reach here before the Rust half is ready. The action stays
        // queued in `AetherQuickActions` and is retried now.
        takeQuickAction()
        // Offer the connect tile once. The system shows its own prompt and owns the result;
        // posting waits until this window is actually visible, which the request requires.
        window.decorView.post { AetherTileService.requestAdd(this) }
    }

    /**
     * Hands the tile's request to Rust, which holds it until the interface is mounted.
     * Called from the same process as the tile, so no intent extra is involved.
     */
    private fun takeQuickAction() {
        val action = AetherQuickActions.take() ?: return
        try {
            AetherVpnNative.quickAction(action)
        } catch (error: Throwable) {
            // The native library may not be loaded yet on the first create; put it back for
            // the resume that follows.
            AetherQuickActions.set(action)
        }
    }

    override fun onPause() {
        if (current === this) current = null
        super.onPause()
    }

    override fun onRequestPermissionsResult(
        requestCode: Int,
        permissions: Array<out String>,
        grantResults: IntArray,
    ) {
        if (requestCode == AetherNotifications.REQUEST) {
            // The tunnel start is retried by Rust; letting it proceed now is the whole
            // point of waiting here.
            AetherNotifications.onResult()
        }
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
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
