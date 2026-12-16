package aether.client.desktop

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context

/**
 * The system clipboard, reached from the engine side over JNI. The WebView's own clipboard
 * API is refused inside this shell (a plain tap is not enough of a gesture there), so the
 * Copy action writes through Android directly.
 */
object AetherClipboard {
    @JvmStatic
    fun copy(context: Context, text: String) {
        val manager = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        manager.setPrimaryClip(ClipData.newPlainText("Aether", text))
    }
}
