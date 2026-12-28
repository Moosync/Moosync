package app.moosync.android

import android.content.Context
import android.content.Intent
import android.content.pm.PackageInstaller
import android.content.pm.PackageManager
import android.util.Log
import org.junit.AfterClass
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.BeforeClass
import org.junit.Test
import org.mockito.MockedStatic
import org.mockito.Mockito

class UpdateInstallReceiverTest {

    companion object {
        private var mockedLog: MockedStatic<Log>? = null

        @JvmStatic
        @BeforeClass
        fun setUpClass() {
            mockedLog = Mockito.mockStatic(Log::class.java)
        }

        @JvmStatic
        @AfterClass
        fun tearDownClass() {
            mockedLog?.close()
        }
    }

    @Test
    fun testGetInstallerPackageNameReturnsEmptyOnException() {
        val context = Mockito.mock(Context::class.java)
        val packageManager = Mockito.mock(PackageManager::class.java)
        Mockito.`when`(context.packageName).thenReturn("app.moosync.android")
        Mockito.`when`(context.packageManager).thenReturn(packageManager)
        @Suppress("DEPRECATION")
        Mockito.`when`(packageManager.getInstallerPackageName("app.moosync.android"))
            .thenThrow(RuntimeException("boom"))

        val installer = UpdateInstallReceiver.getInstallerPackageName(context)

        assertEquals("", installer)
    }

    @Test
    fun testInstallApkReturnsFalseForMissingFile() {
        val context = Mockito.mock(Context::class.java)

        val started = UpdateInstallReceiver.installApk(context, "/nonexistent/moosync-update.apk")

        assertFalse(started)
    }

    @Test
    fun testHandleInstallIntentSuccessDispatchesSuccessResult() {
        var recordedResult: Triple<Boolean, Int, String>? = null
        val context = Mockito.mock(Context::class.java)
        val intent = Mockito.mock(Intent::class.java)
        Mockito.`when`(
            intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE),
        ).thenReturn(PackageInstaller.STATUS_SUCCESS)

        UpdateInstallReceiver.handleInstallIntent(context, intent) { success, status, message ->
            recordedResult = Triple(success, status, message)
        }

        assertEquals(Triple(true, PackageInstaller.STATUS_SUCCESS, ""), recordedResult)
    }

    @Test
    fun testHandleInstallIntentAbortedDispatchesCancelledMessage() {
        var recordedResult: Triple<Boolean, Int, String>? = null
        val context = Mockito.mock(Context::class.java)
        val intent = Mockito.mock(Intent::class.java)
        Mockito.`when`(
            intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE),
        ).thenReturn(PackageInstaller.STATUS_FAILURE_ABORTED)

        UpdateInstallReceiver.handleInstallIntent(context, intent) { success, status, message ->
            recordedResult = Triple(success, status, message)
        }

        assertEquals(
            Triple(false, PackageInstaller.STATUS_FAILURE_ABORTED, "Installation cancelled"),
            recordedResult,
        )
    }

    @Test
    fun testHandleInstallIntentIncompatibleDispatchesSignatureMismatchMessage() {
        var recordedResult: Triple<Boolean, Int, String>? = null
        val context = Mockito.mock(Context::class.java)
        val intent = Mockito.mock(Intent::class.java)
        Mockito.`when`(
            intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE),
        ).thenReturn(PackageInstaller.STATUS_FAILURE_INCOMPATIBLE)

        UpdateInstallReceiver.handleInstallIntent(context, intent) { success, status, message ->
            recordedResult = Triple(success, status, message)
        }

        assertEquals(
            Triple(
                false,
                PackageInstaller.STATUS_FAILURE_INCOMPATIBLE,
                "Update package signature does not match the installed app",
            ),
            recordedResult,
        )
    }

    @Test
    fun testHandleInstallIntentPendingUserActionStartsConfirmationIntent() {
        var recordedResult: Triple<Boolean, Int, String>? = null
        val context = Mockito.mock(Context::class.java)
        val intent = Mockito.mock(Intent::class.java)
        val confirmIntent = Mockito.mock(Intent::class.java)
        Mockito.`when`(
            intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE),
        ).thenReturn(PackageInstaller.STATUS_PENDING_USER_ACTION)
        @Suppress("DEPRECATION")
        Mockito.`when`(intent.getParcelableExtra<Intent>(Intent.EXTRA_INTENT))
            .thenReturn(confirmIntent)

        UpdateInstallReceiver.handleInstallIntent(context, intent) { success, status, message ->
            recordedResult = Triple(success, status, message)
        }

        Mockito.verify(confirmIntent).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        Mockito.verify(context).startActivity(confirmIntent)
        assertTrue(recordedResult == null)
    }
}
