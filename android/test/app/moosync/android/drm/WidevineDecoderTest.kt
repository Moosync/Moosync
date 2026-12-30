package app.moosync.android.drm

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Test

class WidevineDecoderTest {
    @Test
    fun classLoadsWithoutNativeCrashes() {
        val methods = WidevineDecoder::class.java.declaredMethods.map { it.name }.toSet()

        assertEquals(true, methods.contains("restoreKeys"))
        assertEquals(true, methods.contains("getKeyRequest"))
        assertEquals(true, methods.contains("provideKeyResponse"))
        assertEquals(true, methods.contains("configureCodec"))
        assertEquals(true, methods.contains("queuePacket"))
        assertEquals(true, methods.contains("dequeueOutputBuffer"))
        assertEquals(true, methods.contains("getOutputBuffer"))
        assertEquals(true, methods.contains("releaseOutputBuffer"))
        assertEquals(true, methods.contains("flush"))
        assertEquals(true, methods.contains("release"))
        assertFalse(methods.isEmpty())
    }
}
