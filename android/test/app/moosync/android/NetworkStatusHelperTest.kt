package app.moosync.android

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.mockito.Mockito

class NetworkStatusHelperTest {

    @Test
    fun testIsOnlineReturnsTrueWhenInternetAndValidated() {
        val context = Mockito.mock(Context::class.java)
        val manager = Mockito.mock(ConnectivityManager::class.java)
        val network = Mockito.mock(Network::class.java)
        val capabilities = Mockito.mock(NetworkCapabilities::class.java)
        Mockito.`when`(context.getSystemService(Context.CONNECTIVITY_SERVICE)).thenReturn(manager)
        Mockito.`when`(manager.activeNetwork).thenReturn(network)
        Mockito.`when`(manager.getNetworkCapabilities(network)).thenReturn(capabilities)
        Mockito.`when`(capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)).thenReturn(true)
        Mockito.`when`(capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED)).thenReturn(true)

        val result = NetworkStatusHelper.isOnline(context)

        assertTrue(result)
    }

    @Test
    fun testIsOnlineReturnsFalseWhenNoActiveNetwork() {
        val context = Mockito.mock(Context::class.java)
        val manager = Mockito.mock(ConnectivityManager::class.java)
        Mockito.`when`(context.getSystemService(Context.CONNECTIVITY_SERVICE)).thenReturn(manager)
        Mockito.`when`(manager.activeNetwork).thenReturn(null)

        val result = NetworkStatusHelper.isOnline(context)

        assertFalse(result)
    }

    @Test
    fun testIsOnlineReturnsFalseWhenNetworkUnvalidated() {
        val context = Mockito.mock(Context::class.java)
        val manager = Mockito.mock(ConnectivityManager::class.java)
        val network = Mockito.mock(Network::class.java)
        val capabilities = Mockito.mock(NetworkCapabilities::class.java)
        Mockito.`when`(context.getSystemService(Context.CONNECTIVITY_SERVICE)).thenReturn(manager)
        Mockito.`when`(manager.activeNetwork).thenReturn(network)
        Mockito.`when`(manager.getNetworkCapabilities(network)).thenReturn(capabilities)
        Mockito.`when`(capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)).thenReturn(true)
        Mockito.`when`(capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED)).thenReturn(false)

        val result = NetworkStatusHelper.isOnline(context)

        assertFalse(result)
    }

    @Test
    fun testIsOnlineFailsOpenWhenConnectivityManagerMissing() {
        val context = Mockito.mock(Context::class.java)
        Mockito.`when`(context.getSystemService(Context.CONNECTIVITY_SERVICE)).thenReturn(null)

        val result = NetworkStatusHelper.isOnline(context)

        assertTrue(result)
    }
}
