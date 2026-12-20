package aether.client.desktop

import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import org.json.JSONArray
import org.json.JSONObject

/**
 * Lists launchable apps for the per-app routing picker.
 *
 * The result is a JSON array of `{ "package": ..., "label": ... }` sorted by label. The
 * manifest's `<queries>` element is what lets Android 11+ return other packages here.
 */
object AetherApps {
    @JvmStatic
    fun installed(context: Context): String {
        val pm = context.packageManager
        val intent = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER)
        val found = try {
            pm.queryIntentActivities(intent, 0)
        } catch (error: Exception) {
            emptyList()
        }

        val labels = HashMap<String, String>()
        for (entry in found) {
            val packageName = entry.activityInfo?.packageName ?: continue
            // The VPN must always leave Aether itself outside the tunnel.
            if (packageName == context.packageName) continue
            val label = try {
                entry.loadLabel(pm)?.toString()?.trim().orEmpty()
            } catch (error: Exception) {
                ""
            }
            if (label.isNotEmpty() || !labels.containsKey(packageName)) {
                labels[packageName] = label.ifEmpty { packageName }
            }
        }

        val apps = labels.entries
            .sortedWith(compareBy(String.CASE_INSENSITIVE_ORDER) { it.value })
        val result = JSONArray()
        for ((packageName, label) in apps) {
            result.put(
                JSONObject()
                    .put("package", packageName)
                    .put("label", label),
            )
        }
        return result.toString()
    }
}
