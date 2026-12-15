package aether.client.desktop

import android.content.Context
import android.content.Intent
import java.util.concurrent.atomic.AtomicReference

/**
 * A request from the Quick Settings tile to the interface.
 *
 * The tile runs in the same process as the app, so the action is handed over through this
 * object instead of an intent extra. That keeps `MainActivity` free of a custom action a
 * different app could forge: the only thing an outside caller can do is open the app.
 *
 * The activity takes the action on create, resume and onNewIntent, then passes it to Rust.
 * Rust keeps it until the web view has mounted and can consume it, which is what makes a
 * cold start from the tile behave like a tap in the interface.
 */
object AetherQuickActions {
    const val CONNECT = "connect"

    private val pending = AtomicReference<String?>(null)

    fun set(action: String) {
        pending.set(action)
    }

    fun take(): String? = pending.getAndSet(null)

    /** Brings the interface forward after the tile has recorded what it wants. */
    fun open(context: Context) {
        val intent = Intent(context, MainActivity::class.java).apply {
            addFlags(
                Intent.FLAG_ACTIVITY_NEW_TASK or
                    Intent.FLAG_ACTIVITY_CLEAR_TOP or
                    Intent.FLAG_ACTIVITY_SINGLE_TOP,
            )
        }
        context.startActivity(intent)
    }

    fun connect(context: Context) {
        set(CONNECT)
        open(context)
    }
}
