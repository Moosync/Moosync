package app.moosync.android

import android.content.Intent
import android.util.Log

class DeepLinkHandler {
    var pendingDeepLink: String? = null
        private set

    fun handleIntent(intent: Intent?) {
        if (intent == null) return
        val action = intent.action
        val data = intent.dataString
        Log.d("MoosyncAndroid", "DeepLinkHandler handleIntent: action=$action, data=$data")
        val link = when {
            Intent.ACTION_VIEW == action && data != null -> data
            Intent.ACTION_MANAGE_PACKAGE_STORAGE == action -> "moosync://settings/cache"
            else -> null
        }
        if (link != null) {
            try {
                NativeBridge.nativeOnDeepLink(link)
            } catch (e: UnsatisfiedLinkError) {
                Log.w("MoosyncAndroid", "nativeOnDeepLink not linked yet, caching pending deep link", e)
                pendingDeepLink = link
            }
        }
    }

    fun processPendingDeepLink() {
        val link = pendingDeepLink ?: return
        pendingDeepLink = null
        try {
            NativeBridge.nativeOnDeepLink(link)
        } catch (e: UnsatisfiedLinkError) {
            Log.e("MoosyncAndroid", "Failed to invoke nativeOnDeepLink for pending link", e)
        }
    }
}
