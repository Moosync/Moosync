package app.moosync.android

import android.app.Activity
import android.app.Application
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInstaller
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import android.util.Log
import java.io.File
import java.io.FileInputStream
import java.util.concurrent.atomic.AtomicBoolean

class UpdateInstallReceiver : BroadcastReceiver() {

    override fun onReceive(context: Context, intent: Intent) {
        handleInstallIntent(context, intent, defaultResultSink)
    }

    companion object {
        private const val TAG = "MoosyncUpdater"
        private const val SESSION_APK_ENTRY = "moosync_update.apk"

        private val defaultResultSink: (Boolean, Int, String) -> Unit =
            { success, status, message ->
                try {
                    NativeBridge.nativeOnUpdateInstallResult(success, status, message)
                } catch (err: UnsatisfiedLinkError) {
                    Log.e(TAG, "Failed invoking nativeOnUpdateInstallResult", err)
                }
            }

        private val permissionSink: (Boolean) -> Unit = { granted ->
            try {
                NativeBridge.nativeOnInstallPermissionResult(granted)
            } catch (err: UnsatisfiedLinkError) {
                Log.e(TAG, "Failed invoking nativeOnInstallPermissionResult", err)
            }
        }

        private fun extractConfirmIntent(intent: Intent): Intent? =
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                intent.getParcelableExtra(Intent.EXTRA_INTENT, Intent::class.java)
            } else {
                @Suppress("DEPRECATION")
                intent.getParcelableExtra(Intent.EXTRA_INTENT)
            }

        fun handleInstallIntent(
            context: Context,
            intent: Intent,
            onResult: (Boolean, Int, String) -> Unit,
        ) {
            val status = intent.getIntExtra(
                PackageInstaller.EXTRA_STATUS,
                PackageInstaller.STATUS_FAILURE,
            )
            val statusMessage = intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE)

            when (status) {
                PackageInstaller.STATUS_PENDING_USER_ACTION -> {
                    val confirmIntent = extractConfirmIntent(intent) ?: run {
                        onResult(false, status, "Missing system confirmation intent")
                        return
                    }
                    val activity = MainActivity.instance?.get()
                    if (activity != null) {
                        activity.startActivity(confirmIntent)
                    } else {
                        confirmIntent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                        context.startActivity(confirmIntent)
                    }
                }
                PackageInstaller.STATUS_SUCCESS -> {
                    onResult(true, status, "")
                }
                PackageInstaller.STATUS_FAILURE_ABORTED -> {
                    onResult(false, status, "Installation cancelled")
                }
                PackageInstaller.STATUS_FAILURE_INCOMPATIBLE -> {
                    onResult(
                        false,
                        status,
                        "Update package signature does not match the installed app",
                    )
                }
                else -> {
                    val message = statusMessage ?: "Installation failed ($status)"
                    onResult(false, status, message)
                }
            }
        }

        @JvmStatic
        fun getInstallerPackageName(context: Context): String =
            try {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                    context.packageManager
                        .getInstallSourceInfo(context.packageName)
                        .installingPackageName
                        .orEmpty()
                } else {
                    @Suppress("DEPRECATION")
                    context.packageManager
                        .getInstallerPackageName(context.packageName)
                        .orEmpty()
                }
            } catch (err: Exception) {
                Log.e(TAG, "Failed querying installer package name", err)
                ""
            }

        @JvmStatic
        fun canRequestPackageInstalls(context: Context): Boolean =
            Build.VERSION.SDK_INT < Build.VERSION_CODES.O ||
                context.packageManager.canRequestPackageInstalls()

        @JvmStatic
        fun openUnknownSourcesSettings(context: Context) {
            val application = context.applicationContext as? Application
            if (application != null) {
                val sawPause = AtomicBoolean(false)
                val callbacks = object : Application.ActivityLifecycleCallbacks {
                    override fun onActivityCreated(activity: Activity, savedInstanceState: Bundle?) {}
                    override fun onActivityStarted(activity: Activity) {}
                    override fun onActivityResumed(activity: Activity) {
                        if (sawPause.compareAndSet(true, false)) {
                            application.unregisterActivityLifecycleCallbacks(this)
                            permissionSink(canRequestPackageInstalls(context))
                        }
                    }

                    override fun onActivityPaused(activity: Activity) {
                        sawPause.set(true)
                    }

                    override fun onActivityStopped(activity: Activity) {}
                    override fun onActivitySaveInstanceState(activity: Activity, outState: Bundle) {}
                    override fun onActivityDestroyed(activity: Activity) {}
                }
                application.registerActivityLifecycleCallbacks(callbacks)
            }

            val intent = Intent(
                Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                Uri.parse("package:${context.packageName}"),
            )
            if (context is Activity) {
                context.runOnUiThread {
                    try {
                        context.startActivity(intent)
                    } catch (err: Exception) {
                        Log.e(TAG, "Failed opening unknown sources settings", err)
                        permissionSink(false)
                    }
                }
            } else {
                intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                try {
                    context.startActivity(intent)
                } catch (err: Exception) {
                    Log.e(TAG, "Failed opening unknown sources settings", err)
                    permissionSink(false)
                }
            }
        }

        @JvmStatic
        fun installApk(context: Context, apkPath: String): Boolean {
            val apkFile = File(apkPath)
            if (!apkFile.isFile) {
                Log.e(TAG, "APK update file does not exist: $apkPath")
                return false
            }

            val packageInstaller = context.packageManager.packageInstaller
            var session: PackageInstaller.Session? = null
            return try {
                val params = PackageInstaller.SessionParams(
                    PackageInstaller.SessionParams.MODE_FULL_INSTALL,
                )
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                    params.setRequireUserAction(
                        PackageInstaller.SessionParams.USER_ACTION_NOT_REQUIRED,
                    )
                }
                val sessionId = packageInstaller.createSession(params)
                session = packageInstaller.openSession(sessionId)

                FileInputStream(apkFile).use { input ->
                    session.openWrite(SESSION_APK_ENTRY, 0, apkFile.length()).use { output ->
                        input.copyTo(output)
                        session.fsync(output)
                    }
                }

                val callbackIntent = Intent(context, UpdateInstallReceiver::class.java)
                val flags = PendingIntent.FLAG_UPDATE_CURRENT or
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                        PendingIntent.FLAG_MUTABLE
                    } else {
                        0
                    }
                val pendingIntent = PendingIntent.getBroadcast(
                    context,
                    sessionId,
                    callbackIntent,
                    flags,
                )
                session.commit(pendingIntent.intentSender)
                true
            } catch (err: Exception) {
                Log.e(TAG, "Failed creating or committing PackageInstaller session", err)
                try {
                    session?.abandon()
                } catch (abandonErr: Exception) {
                    Log.e(TAG, "Failed abandoning PackageInstaller session", abandonErr)
                }
                false
            } finally {
                try {
                    session?.close()
                } catch (closeErr: Exception) {
                    Log.e(TAG, "Failed closing PackageInstaller session", closeErr)
                }
            }
        }
    }
}
