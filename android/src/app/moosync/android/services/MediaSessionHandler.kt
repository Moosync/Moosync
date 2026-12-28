package app.moosync.android.services

import android.app.PendingIntent
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.media.MediaMetadata
import android.media.session.MediaSession
import android.media.session.PlaybackState
import android.os.Build
import android.util.Log
import app.moosync.android.R
import java.io.File
import java.net.URI
import java.net.URL
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors

class MediaSessionHandler(private val mContext: Context) {

    private val mMediaSession: MediaSession
    private val mExecutor: ExecutorService = Executors.newSingleThreadExecutor()
    private var lastPlaybackState: Int = PlaybackState.STATE_PAUSED
    private var lastPositionMs: Long = 0L
    private var lastSpeed: Float = 0.0f
    var repeatMode: Int = REPEAT_NONE
        private set

    val sessionToken: MediaSession.Token
        get() = mMediaSession.sessionToken

    init {
        mMediaSession = createMediaSession(mContext)
    }

    fun setCommunicatorCallback(callback: MediaSession.Callback) {
        mMediaSession.setCallback(callback)
    }

    private fun createMediaSession(context: Context): MediaSession {
        val mediaButtonReceiverComponentName = ComponentName(
            context.applicationContext,
            MediaButtonIntentReceiver::class.java
        )

        val mediaSession = MediaSession(
            context,
            "app.moosync.android"
        ).apply {
            isActive = true
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                setMediaButtonBroadcastReceiver(mediaButtonReceiverComponentName)
            } else {
                val mediaButtonIntent = Intent(Intent.ACTION_MEDIA_BUTTON).apply {
                    component = mediaButtonReceiverComponentName
                }
                val mediaButtonReceiverPendingIntent = PendingIntent.getBroadcast(
                    context.applicationContext, 0, mediaButtonIntent,
                    PendingIntent.FLAG_IMMUTABLE
                )
                @Suppress("DEPRECATION")
                setMediaButtonReceiver(mediaButtonReceiverPendingIntent)
            }
        }

        return mediaSession
    }

    fun updatePlayerState(state: Int, positionMs: Long) {
        lastPlaybackState = mapPlaybackState(state)
        lastPositionMs = positionMs
        lastSpeed = if (state == MoosyncService.STATE_PLAYING) 1.0f else 0.0f
        mMediaSession.setPlaybackState(buildPlaybackState())
    }

    fun updateRepeatMode(mode: Int) {
        repeatMode = mode
        mMediaSession.setPlaybackState(buildPlaybackState())
    }

    private fun buildPlaybackState(): PlaybackState {
        return PlaybackState.Builder()
            .setState(lastPlaybackState, lastPositionMs, lastSpeed)
            .setActions(Actions.PLAYBACK_STATE_ACTIONS)
            .addCustomAction(
                PlaybackState.CustomAction.Builder(
                    ACTION_SHUFFLE,
                    "Shuffle",
                    R.drawable.ic_shuffle
                ).build()
            )
            .addCustomAction(
                PlaybackState.CustomAction.Builder(
                    ACTION_REPEAT,
                    repeatLabel(repeatMode),
                    repeatIconRes(repeatMode)
                ).build()
            )
            .build()
    }

    fun resolveThumbnailFile(uri: String): File? = resolveThumbnailFile(mContext.filesDir, uri)

    companion object {
        const val ACTION_SHUFFLE = "app.moosync.android.ACTION_SHUFFLE"
        const val ACTION_REPEAT = "app.moosync.android.ACTION_REPEAT"
        const val REPEAT_NONE = 0
        const val REPEAT_ONCE = 1
        const val REPEAT_INFINITE = 2

        fun repeatIconRes(mode: Int): Int {
            return when (mode) {
                REPEAT_ONCE -> R.drawable.ic_repeat_one
                REPEAT_INFINITE -> R.drawable.ic_repeat_all
                else -> R.drawable.ic_repeat_off
            }
        }

        fun repeatLabel(mode: Int): String {
            return when (mode) {
                REPEAT_ONCE -> "Repeat One"
                REPEAT_INFINITE -> "Repeat All"
                else -> "Repeat Off"
            }
        }

        fun mapPlaybackState(state: Int): Int {
            return when (state) {
                MoosyncService.STATE_PLAYING -> PlaybackState.STATE_PLAYING
                MoosyncService.STATE_LOADING -> PlaybackState.STATE_BUFFERING
                else -> PlaybackState.STATE_PAUSED
            }
        }

        fun resolveThumbnailFile(filesDir: File?, uri: String): File? {
            val cleanPath = if (uri.startsWith("file://")) uri.removePrefix("file://") else uri
            val directFile = File(cleanPath)
            if (directFile.exists()) return directFile

            val appDataDir = filesDir?.parentFile
            if (appDataDir != null) {
                if (cleanPath.startsWith("/data/data/")) {
                    val subPath = cleanPath.replaceFirst("^/data/data/[^/]+/?".toRegex(), "")
                    val altFile = File(appDataDir, subPath)
                    if (altFile.exists()) return altFile
                } else if (cleanPath.startsWith("/data/user/")) {
                    val subPath = cleanPath.replaceFirst("^/data/user/[0-9]+/[^/]+/?".toRegex(), "")
                    val altFile = File(appDataDir, subPath)
                    if (altFile.exists()) return altFile
                }
            }
            return null
        }
    }

    private fun loadThumbnailBitmap(uri: String): Bitmap? {
        return try {
            if (uri.startsWith("http://") || uri.startsWith("https://")) {
                URI.create(uri).toURL().openStream().use { inputStream ->
                    BitmapFactory.decodeStream(inputStream)
                }
            } else if (uri.startsWith("content://")) {
                mContext.contentResolver.openInputStream(android.net.Uri.parse(uri))?.use { inputStream ->
                    BitmapFactory.decodeStream(inputStream)
                }
            } else {
                val file = resolveThumbnailFile(uri)
                if (file != null && file.exists()) {
                    BitmapFactory.decodeFile(file.absolutePath)
                } else {
                    Log.w("MoosyncAndroid", "Thumbnail file does not exist: $uri")
                    null
                }
            }
        } catch (e: Exception) {
            Log.e("MoosyncAndroid", "Error loading thumbnail: ${e.message}")
            null
        }
    }

    fun updateMetadata(
        title: String?,
        artistName: String?,
        albumName: String?,
        durationMs: Long,
        thumbnailUri: String?,
        onBitmapLoaded: ((Bitmap?) -> Unit)? = null
    ) {
        val builder = MediaMetadata.Builder()
            .putString(MediaMetadata.METADATA_KEY_TITLE, title)
            .putString(MediaMetadata.METADATA_KEY_ARTIST, artistName ?: "")
            .putString(MediaMetadata.METADATA_KEY_ALBUM, albumName ?: "")
            .putLong(MediaMetadata.METADATA_KEY_DURATION, durationMs)

        mMediaSession.setMetadata(builder.build())

        if (thumbnailUri != null) {
            mExecutor.submit {
                val bitmap = loadThumbnailBitmap(thumbnailUri)
                if (bitmap != null) {
                    builder.putBitmap(MediaMetadata.METADATA_KEY_ART, bitmap)
                    mMediaSession.setMetadata(builder.build())
                }
                onBitmapLoaded?.invoke(bitmap)
            }
        } else {
            onBitmapLoaded?.invoke(null)
        }
    }

    fun release() {
        mMediaSession.isActive = false
        mMediaSession.release()
        mExecutor.shutdown()
    }
}
