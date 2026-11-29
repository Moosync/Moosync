package app.moosync.android

import android.app.NativeActivity
import android.content.Intent
import android.os.Build
import android.os.Bundle
import android.util.Log
import android.view.WindowInsets

class MainActivity : NativeActivity() {
    val deepLinkHandler = DeepLinkHandler()
    val storagePickerHandler = StoragePickerHandler(this)
    val permissionHandler = PermissionHandler(this)
    private val backPressHandler = BackPressHandler {
        @Suppress("DEPRECATION")
        super.onBackPressed()
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        hasRunBefore = true
        isActivityAlive = true
        app.moosync.android.services.MoosyncService.isTaskRemoved = false
        super.onCreate(savedInstanceState)
        Log.d("MoosyncAndroid", "MainActivity onCreate - Slint app starting via NativeActivity")
        setupWindowInsetsListener()
        val serviceIntent = Intent(this, app.moosync.android.services.MoosyncService::class.java)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            startForegroundService(serviceIntent)
        } else {
            startService(serviceIntent)
        }
        deepLinkHandler.handleIntent(intent)
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus) {
            window?.decorView?.rootWindowInsets?.let { dispatchWindowInsets(it) }
        }
    }

    override fun onAttachedToWindow() {
        super.onAttachedToWindow()
        window?.decorView?.rootWindowInsets?.let { dispatchWindowInsets(it) }
    }

    private fun setupWindowInsetsListener() {
        val decorView = window?.decorView ?: return
        decorView.setOnApplyWindowInsetsListener { view, insets ->
            dispatchWindowInsets(insets)
            view.onApplyWindowInsets(insets)
        }
        decorView.addOnLayoutChangeListener { view, _, _, _, _, _, _, _, _ ->
            view.rootWindowInsets?.let { dispatchWindowInsets(it) }
        }
        decorView.requestApplyInsets()
    }

    private fun dispatchWindowInsets(insets: WindowInsets) {
        val density = resources.displayMetrics.density.coerceAtLeast(1f)
        val (topPx, bottomPx) = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            val sysInsets = insets.getInsetsIgnoringVisibility(
                WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout()
            )
            val gestureInsets = insets.getInsets(WindowInsets.Type.mandatorySystemGestures())
            maxOf(sysInsets.top, gestureInsets.top) to maxOf(sysInsets.bottom, gestureInsets.bottom)
        } else {
            @Suppress("DEPRECATION")
            insets.systemWindowInsetTop to insets.systemWindowInsetBottom
        }
        val topDp = topPx / density
        val bottomDp = bottomPx / density
        Log.d("MoosyncAndroid", "dispatchWindowInsets: topPx=$topPx bottomPx=$bottomPx density=$density topDp=$topDp bottomDp=$bottomDp")
        try {
            NativeBridge.nativeOnWindowInsetsChanged(topDp, bottomDp)
        } catch (e: UnsatisfiedLinkError) {
            Log.w("MoosyncAndroid", "nativeOnWindowInsetsChanged not yet registered", e)
        }
    }

    override fun onNewIntent(intent: Intent?) {
        super.onNewIntent(intent)
        setIntent(intent)
        deepLinkHandler.handleIntent(intent)
    }

    fun processPendingDeepLink() = deepLinkHandler.processPendingDeepLink()

    fun openDirectoryPicker() = storagePickerHandler.openDirectoryPicker()

    fun openFilePicker(filter: String) = storagePickerHandler.openFilePicker(filter)

    fun hasAudioPermission(): Boolean = permissionHandler.hasAudioPermission()

    fun requestAudioPermission() = permissionHandler.requestAudioPermission()

    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        storagePickerHandler.onActivityResult(requestCode, resultCode, data)
    }

    override fun onRequestPermissionsResult(
        requestCode: Int,
        permissions: Array<out String>,
        grantResults: IntArray
    ) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        permissionHandler.onRequestPermissionsResult(requestCode, permissions, grantResults)
    }

    @Deprecated("Deprecated in Java")
    override fun onBackPressed() {
        backPressHandler.onBackPressed()
    }

    override fun onDestroy() {
        isActivityAlive = false
        super.onDestroy()
        Log.d("MoosyncAndroid", "MainActivity onDestroy")
    }

    companion object {
        @Volatile var isActivityAlive: Boolean = false
        @Volatile var hasRunBefore: Boolean = false

        init {
            NativeBridge.init()
        }
    }
}
