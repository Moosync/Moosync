package app.moosync.android.drm

import android.media.MediaCodec
import android.media.MediaCrypto
import android.media.MediaDrm
import android.media.MediaFormat
import android.media.NotProvisionedException
import android.util.Base64
import android.util.Log
import java.nio.ByteBuffer
import java.util.UUID

/**
 * Widevine MediaDrm + MediaCrypto + MediaCodec wrapper using direct ByteBuffers
 * for zero-copy packet submission and PCM output reading from Rust.
 */
class WidevineDecoder(private val serviceCert: ByteArray?) {
    companion object {
        private const val TAG = "MoosyncWidevine"
        private val WIDEVINE_UUID = UUID(-0x121074568629b532L, -0x5c37d8232ae2de13L)
        private const val MODE_UNENCRYPTED = 0
        private const val MODE_AES_CTR = 1
        private const val MODE_AES_CBC = 2
        private const val TIMEOUT_US = 10_000L
    }

    private var mediaDrm: MediaDrm = openMediaDrm(forceL3 = false)
    private var mediaCrypto: MediaCrypto? = null
    private var mediaCodec: MediaCodec? = null
    private var sessionId: ByteArray? = null
    private var usingL3 = false
    private val bufferInfo = MediaCodec.BufferInfo()
    private val cryptoInfo = MediaCodec.CryptoInfo()
    private val pattern = MediaCodec.CryptoInfo.Pattern(0, 0)

    var outputSampleRate: Int = 0
        private set
    var outputChannels: Int = 0
        private set
    var outputPcmEncoding: Int = 2
        private set
    var outputOffset: Int = 0
        private set
    var outputSize: Int = 0
        private set
    var outputEos: Boolean = false
        private set
    var lastError: String = ""
        private set
    var provisionUrl: String = ""
        private set
    var provisionData: ByteArray? = null
        private set

    private fun openMediaDrm(forceL3: Boolean): MediaDrm {
        val drm = MediaDrm(WIDEVINE_UUID)
        if (forceL3) {
            try {
                drm.setPropertyString("securityLevel", "L3")
                usingL3 = true
            } catch (t: Throwable) {
                Log.w(TAG, "Failed to force Widevine L3 security level", t)
            }
        }
        val cert = this.serviceCert
        if (cert != null && cert.isNotEmpty()) {
            try {
                drm.setPropertyByteArray("serviceCertificate", cert)
            } catch (t: Throwable) {
                Log.w(TAG, "Failed to apply Widevine serviceCertificate", t)
            }
        }
        return drm
    }

    private fun ensureSession(): ByteArray {
        sessionId?.let { return it }
        val opened = try {
            mediaDrm.openSession()
        } catch (npe: NotProvisionedException) {
            val req = mediaDrm.provisionRequest
            provisionUrl = req.defaultUrl
            provisionData = req.data
            throw npe
        }
        sessionId = opened
        return opened
    }

    /** Supplies the provisioning server response after a NotProvisionedException. */
    fun provideProvisionResponse(response: ByteArray): Boolean {
        return try {
            mediaDrm.provideProvisionResponse(response)
            provisionUrl = ""
            provisionData = null
            true
        } catch (t: Throwable) {
            lastError = t.message ?: "provideProvisionResponse failed"
            Log.e(TAG, lastError, t)
            false
        }
    }

    /** Restores a previously persisted offline Widevine license keySetId. */
    fun restoreKeys(keySetIdBase64: String): Boolean {
        return try {
            val keySetId = Base64.decode(keySetIdBase64, Base64.NO_WRAP)
            val sid = ensureSession()
            mediaDrm.restoreKeys(sid, keySetId)
            true
        } catch (npe: NotProvisionedException) {
            lastError = "PROVISIONING_REQUIRED"
            false
        } catch (t: Throwable) {
            lastError = t.message ?: "restoreKeys failed"
            Log.w(TAG, lastError, t)
            false
        }
    }

    /** Generates a Widevine key request challenge (offline/persistent or streaming). */
    fun getKeyRequest(pssh: ByteArray, mime: String, offline: Boolean): ByteArray? {
        return try {
            val sid = ensureSession()
            val keyType = if (offline) MediaDrm.KEY_TYPE_OFFLINE else MediaDrm.KEY_TYPE_STREAMING
            mediaDrm.getKeyRequest(sid, pssh, mime, keyType, null).data
        } catch (npe: NotProvisionedException) {
            lastError = "PROVISIONING_REQUIRED"
            null
        } catch (t: Throwable) {
            if (!usingL3 && fallbackToL3()) {
                return getKeyRequest(pssh, mime, offline)
            }
            lastError = t.message ?: "getKeyRequest failed"
            Log.e(TAG, lastError, t)
            null
        }
    }

    /** Feeds the license server response and returns a base64 keySetId for offline licenses. */
    fun provideKeyResponse(license: ByteArray): String? {
        return try {
            val sid = ensureSession()
            val keySetId = mediaDrm.provideKeyResponse(sid, license)
            if (keySetId != null && keySetId.isNotEmpty()) {
                Base64.encodeToString(keySetId, Base64.NO_WRAP)
            } else {
                ""
            }
        } catch (t: Throwable) {
            lastError = t.message ?: "provideKeyResponse failed"
            Log.e(TAG, lastError, t)
            null
        }
    }

    private fun fallbackToL3(): Boolean {
        return try {
            sessionId?.let { runCatching { mediaDrm.closeSession(it) } }
            sessionId = null
            runCatching { mediaCrypto?.release() }
            mediaCrypto = null
            runCatching { mediaDrm.close() }
            mediaDrm = openMediaDrm(forceL3 = true)
            usingL3
        } catch (t: Throwable) {
            Log.e(TAG, "Widevine L3 fallback failed", t)
            false
        }
    }

    /** Creates MediaCrypto and starts a MediaCodec audio decoder for the active DRM session. */
    fun configureCodec(
        mime: String,
        sampleRate: Int,
        channels: Int,
        csd0: ByteArray?,
        csd1: ByteArray?,
        csd2: ByteArray?,
    ): Boolean {
        return try {
            val sid = ensureSession()
            val crypto = MediaCrypto(WIDEVINE_UUID, sid)
            val codec = MediaCodec.createDecoderByType(mime)
            val format = MediaFormat.createAudioFormat(mime, sampleRate, channels)
            csd0?.takeIf { it.isNotEmpty() }?.let { format.setByteBuffer("csd-0", ByteBuffer.wrap(it)) }
            csd1?.takeIf { it.isNotEmpty() }?.let { format.setByteBuffer("csd-1", ByteBuffer.wrap(it)) }
            csd2?.takeIf { it.isNotEmpty() }?.let { format.setByteBuffer("csd-2", ByteBuffer.wrap(it)) }
            codec.configure(format, null, crypto, 0)
            codec.start()
            mediaCrypto = crypto
            mediaCodec = codec
            outputSampleRate = sampleRate
            outputChannels = channels
            outputEos = false
            true
        } catch (t: Throwable) {
            lastError = t.message ?: "configureCodec failed"
            Log.e(TAG, lastError, t)
            false
        }
    }

    /** Queues one compressed audio packet directly from a native ByteBuffer into MediaCodec. */
    fun queuePacket(
        input: ByteBuffer,
        size: Int,
        ptsUs: Long,
        mode: Int,
        cryptBlocks: Int,
        skipBlocks: Int,
        keyId: ByteArray?,
        iv: ByteArray?,
        clearBytes: IntArray?,
        cipherBytes: IntArray?,
    ): Boolean {
        val codec = mediaCodec ?: return false
        return try {
            val inputIndex = codec.dequeueInputBuffer(TIMEOUT_US)
            if (inputIndex < 0) {
                return false
            }
            val codecInput = codec.getInputBuffer(inputIndex) ?: return false
            codecInput.clear()
            input.rewind()
            codecInput.put(input)

            if (mode == MODE_UNENCRYPTED || keyId == null || iv == null) {
                codec.queueInputBuffer(inputIndex, 0, size, ptsUs, 0)
            } else {
                val cryptoMode = when (mode) {
                    MODE_AES_CBC -> MediaCodec.CRYPTO_MODE_AES_CBC
                    else -> MediaCodec.CRYPTO_MODE_AES_CTR
                }
                val numSubSamples = if (clearBytes != null && cipherBytes != null && clearBytes.isNotEmpty()) {
                    clearBytes.size
                } else {
                    1
                }
                val numClear = if (clearBytes != null && clearBytes.isNotEmpty()) clearBytes else intArrayOf(0)
                val numCipher = if (cipherBytes != null && cipherBytes.isNotEmpty()) cipherBytes else intArrayOf(size)
                cryptoInfo.set(numSubSamples, numClear, numCipher, keyId, iv, cryptoMode)
                if (cryptoMode == MediaCodec.CRYPTO_MODE_AES_CBC) {
                    pattern.set(cryptBlocks, skipBlocks)
                    cryptoInfo.setPattern(pattern)
                }
                codec.queueSecureInputBuffer(inputIndex, 0, cryptoInfo, ptsUs, 0)
            }
            true
        } catch (t: Throwable) {
            lastError = t.message ?: "queuePacket failed"
            Log.e(TAG, lastError, t)
            false
        }
    }

    /** Signals end-of-stream to MediaCodec so remaining buffered PCM frames drain. */
    fun queueEos() {
        val codec = mediaCodec ?: return
        val inputIndex = codec.dequeueInputBuffer(TIMEOUT_US)
        if (inputIndex >= 0) {
            codec.queueInputBuffer(inputIndex, 0, 0, 0L, MediaCodec.BUFFER_FLAG_END_OF_STREAM)
        }
    }

    /** Dequeues the next decoded PCM output buffer index, or a negative status code. */
    fun dequeueOutputBuffer(): Int {
        val codec = mediaCodec ?: return -1
        while (true) {
            val outIndex = codec.dequeueOutputBuffer(bufferInfo, TIMEOUT_US)
            if (outIndex == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) {
                val fmt = codec.outputFormat
                if (fmt.containsKey(MediaFormat.KEY_SAMPLE_RATE)) {
                    outputSampleRate = fmt.getInteger(MediaFormat.KEY_SAMPLE_RATE)
                }
                if (fmt.containsKey(MediaFormat.KEY_CHANNEL_COUNT)) {
                    outputChannels = fmt.getInteger(MediaFormat.KEY_CHANNEL_COUNT)
                }
                if (fmt.containsKey(MediaFormat.KEY_PCM_ENCODING)) {
                    outputPcmEncoding = fmt.getInteger(MediaFormat.KEY_PCM_ENCODING)
                }
            } else if (outIndex >= 0) {
                outputOffset = bufferInfo.offset
                outputSize = bufferInfo.size
                outputEos = (bufferInfo.flags and MediaCodec.BUFFER_FLAG_END_OF_STREAM) != 0
                return outIndex
            } else {
                return outIndex
            }
        }
    }

    /** Returns the direct ByteBuffer backing a dequeued MediaCodec output frame. */
    fun getOutputBuffer(index: Int): ByteBuffer? = mediaCodec?.getOutputBuffer(index)

    /** Releases a previously dequeued MediaCodec output buffer back to the codec. */
    fun releaseOutputBuffer(index: Int) {
        mediaCodec?.releaseOutputBuffer(index, false)
    }

    /** Flushes buffered MediaCodec frames after a seek. */
    fun flush() {
        outputEos = false
        outputSize = 0
        runCatching { mediaCodec?.flush() }
    }

    /** Releases MediaCodec, MediaCrypto, DRM session, and MediaDrm resources. */
    fun release() {
        runCatching { mediaCodec?.stop() }
        runCatching { mediaCodec?.release() }
        mediaCodec = null
        runCatching { mediaCrypto?.release() }
        mediaCrypto = null
        sessionId?.let { runCatching { mediaDrm.closeSession(it) } }
        sessionId = null
        runCatching { mediaDrm.close() }
    }
}
