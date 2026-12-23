package app.moosync.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class WebViewLoginActivityTest {
    @Test
    fun filterCookieHeaderKeepsExactAllowedNames() {
        val allowed = setOf("session", "jwt")
        val header = "session=abc=123==; session_extra=bad; jwt=tok; other=skip; empty="

        val result = WebViewLoginActivity.filterCookieHeader(header, allowed)

        assertEquals(2, result.size)
        assertEquals("abc=123==", result["session"])
        assertEquals("tok", result["jwt"])
        assertFalse(result.containsKey("session_extra"))
        assertFalse(result.containsKey("other"))
    }

    @Test
    fun isAllowedNavigationRejectsUnsafeSchemes() {
        assertTrue(WebViewLoginActivity.isAllowedNavigation("https://music.example.com/login"))
        assertTrue(WebViewLoginActivity.isAllowedNavigation("http://localhost:8080/callback"))
        assertTrue(WebViewLoginActivity.isAllowedNavigation("moosync://auth?code=1"))
        assertTrue(WebViewLoginActivity.isAllowedNavigation("about:blank"))
        assertFalse(WebViewLoginActivity.isAllowedNavigation("javascript:alert(1)"))
        assertFalse(WebViewLoginActivity.isAllowedNavigation("file:///etc/passwd"))
    }
}
