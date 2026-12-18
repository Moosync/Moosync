package app.moosync.android.services

import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.media.session.MediaSession
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Bundle
import android.os.IBinder
import android.os.PowerManager
import android.util.Log
import android.view.KeyEvent
import app.moosync.android.MainActivity
import app.moosync.android.NativeBridge
import app.moosync.android.services.Constants.NOTIFICATION_ID

open class MoosyncService : Service() {

    private lateinit var mediaSessionHandler: MediaSessionHandler
    private lateinit var notificationHandler: NotificationHandler
    private var wakeLock: PowerManager.WakeLock? = null
    private var wifiLock: WifiManager.WifiLock? = null
    private var audioManager: AudioManager? = null
    private var audioFocusRequest: AudioFocusRequest? = null
    @Volatile private var hasAudioFocus: Boolean = false
    @Volatile private var pausedByAudioFocus: Boolean = false

    private val audioFocusChangeListener = AudioManager.OnAudioFocusChangeListener { focusChange ->
        when (focusChange) {
            AudioManager.AUDIOFOCUS_LOSS -> {
                Log.d("MoosyncAndroid", "AudioFocus: AUDIOFOCUS_LOSS")
                pausedByAudioFocus = false
                abandonAudioFocus()
                NativeBridge.nativeOnPause()
            }
            AudioManager.AUDIOFOCUS_LOSS_TRANSIENT -> {
                Log.d("MoosyncAndroid", "AudioFocus: AUDIOFOCUS_LOSS_TRANSIENT")
                if (notificationHandler.isPlaying) {
                    pausedByAudioFocus = true
                    NativeBridge.nativeOnPause()
                }
            }
            AudioManager.AUDIOFOCUS_GAIN -> {
                Log.d("MoosyncAndroid", "AudioFocus: AUDIOFOCUS_GAIN")
                if (pausedByAudioFocus) {
                    pausedByAudioFocus = false
                    NativeBridge.nativeOnPlay()
                }
            }
        }
    }

    override fun onCreate() {
        super.onCreate()
        Log.d("MoosyncAndroid", "MoosyncService onCreate")

        val powerManager = getSystemService(Context.POWER_SERVICE) as PowerManager
        wakeLock = powerManager.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "Moosync::PlaybackWakeLock").apply {
            setReferenceCounted(false)
        }
        val wifiManager = applicationContext.getSystemService(Context.WIFI_SERVICE) as WifiManager
        val wifiMode = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            WifiManager.WIFI_MODE_FULL_LOW_LATENCY
        } else {
            @Suppress("DEPRECATION")
            WifiManager.WIFI_MODE_FULL_HIGH_PERF
        }
        wifiLock = wifiManager.createWifiLock(wifiMode, "Moosync::PlaybackWifiLock").apply {
            setReferenceCounted(false)
        }
        audioManager = getSystemService(Context.AUDIO_SERVICE) as AudioManager

        isNotificationActive = true
        isTaskRemoved = false
        instance = this

        mediaSessionHandler = MediaSessionHandler(this)
        notificationHandler = NotificationHandler(this, mediaSessionHandler.sessionToken)

        mediaSessionHandler.setCommunicatorCallback(
            object : MediaSession.Callback() {
                override fun onPlay() {
                    Log.d("MoosyncAndroid", "MediaSession: onPlay")
                    NativeBridge.nativeOnPlay()
                }

                override fun onPause() {
                    Log.d("MoosyncAndroid", "MediaSession: onPause")
                    NativeBridge.nativeOnPause()
                }

                override fun onStop() {
                    Log.d("MoosyncAndroid", "MediaSession: onStop")
                    NativeBridge.nativeOnStop()
                }

                override fun onSeekTo(pos: Long) {
                    Log.d("MoosyncAndroid", "MediaSession: onSeekTo $pos")
                    NativeBridge.nativeOnSeekTo(pos)
                }

                override fun onSkipToNext() {
                    Log.d("MoosyncAndroid", "MediaSession: onSkipToNext")
                    NativeBridge.nativeOnSkipToNext()
                }

                override fun onSkipToPrevious() {
                    Log.d("MoosyncAndroid", "MediaSession: onSkipToPrevious")
                    NativeBridge.nativeOnSkipToPrevious()
                }

                override fun onCustomAction(action: String, extras: Bundle?) {
                    Log.d("MoosyncAndroid", "MediaSession: onCustomAction $action")
                    when (action) {
                        MediaSessionHandler.ACTION_SHUFFLE -> NativeBridge.nativeOnShuffle()
                        MediaSessionHandler.ACTION_REPEAT -> NativeBridge.nativeOnRepeat()
                    }
                }
            }
        )

        val pendingMeta = pendingMetadata
        if (pendingMeta != null) {
            notificationHandler.updateMetadata(
                pendingMeta.title,
                pendingMeta.artistName,
                pendingMeta.albumName
            )
        }

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            startForeground(
                NOTIFICATION_ID,
                notificationHandler.notification!!,
                ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK
            )
        } else {
            startForeground(NOTIFICATION_ID, notificationHandler.notification!!)
        }

        instance = this

        if (pendingMeta != null) {
            updateMetadata(
                pendingMeta.title,
                pendingMeta.artistName,
                pendingMeta.albumName,
                pendingMeta.durationMs,
                pendingMeta.thumbnailUri
            )
        }
        pendingPlayerState?.let {
            updatePlayerState(it.state, it.positionMs)
        }
        pendingRepeatMode?.let {
            updateRepeatMode(it)
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            Intent.ACTION_MEDIA_BUTTON -> {
                val keyEvent = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    intent.getParcelableExtra(Intent.EXTRA_KEY_EVENT, KeyEvent::class.java)
                } else {
                    @Suppress("DEPRECATION")
                    intent.getParcelableExtra<KeyEvent>(Intent.EXTRA_KEY_EVENT)
                }
                if (keyEvent != null && keyEvent.action == KeyEvent.ACTION_DOWN) {
                    handleMediaKeyEvent(keyEvent.keyCode)
                }
            }
            MediaSessionHandler.ACTION_SHUFFLE -> {
                Log.d("MoosyncAndroid", "onStartCommand: ACTION_SHUFFLE")
                NativeBridge.nativeOnShuffle()
            }
            MediaSessionHandler.ACTION_REPEAT -> {
                Log.d("MoosyncAndroid", "onStartCommand: ACTION_REPEAT")
                NativeBridge.nativeOnRepeat()
            }
        }
        return START_NOT_STICKY
    }

    override fun onTaskRemoved(rootIntent: Intent?) {
        super.onTaskRemoved(rootIntent)
        Log.d("MoosyncAndroid", "MoosyncService onTaskRemoved")
        isTaskRemoved = true
        checkShouldKillApp()
    }

    open fun handleMediaKeyEvent(keyCode: Int) {
        Log.d("MoosyncAndroid", "handleMediaKeyEvent: keyCode=$keyCode")
        when (keyCode) {
            KeyEvent.KEYCODE_MEDIA_PLAY -> NativeBridge.nativeOnPlay()
            KeyEvent.KEYCODE_MEDIA_PAUSE -> NativeBridge.nativeOnPause()
            KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE, KeyEvent.KEYCODE_HEADSETHOOK -> {
                if (notificationHandler.isPlaying) {
                    NativeBridge.nativeOnPause()
                } else {
                    NativeBridge.nativeOnPlay()
                }
            }
            KeyEvent.KEYCODE_MEDIA_STOP -> NativeBridge.nativeOnStop()
            KeyEvent.KEYCODE_MEDIA_NEXT -> NativeBridge.nativeOnSkipToNext()
            KeyEvent.KEYCODE_MEDIA_PREVIOUS -> NativeBridge.nativeOnSkipToPrevious()
        }
    }

    open fun checkShouldKillApp() {
        val taskRemoved = isTaskRemoved || !MainActivity.isActivityAlive
        if (shouldKillApp(taskRemoved, isNotificationActive)) {
            Log.d("MoosyncAndroid", "MoosyncService: Task removed and notification dismissed -> killing app")
            killApp()
        }
    }

    open fun killApp() {
        releaseWakeLock()
        abandonAudioFocus()
        try {
            NativeBridge.nativeOnStop()
        } catch (_: Exception) {}
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
                stopForeground(STOP_FOREGROUND_REMOVE)
            } else {
                @Suppress("DEPRECATION")
                stopForeground(true)
            }
        } catch (_: Exception) {}
        try {
            MainActivity.instance?.get()?.finishAndRemoveTask()
        } catch (_: Exception) {}
        stopSelf()
        android.os.Process.killProcess(android.os.Process.myPid())
        kotlin.system.exitProcess(0)
    }

    private fun acquireWakeLock() {
        try {
            if (wakeLock?.isHeld == false) {
                wakeLock?.acquire()
            }
            if (wifiLock?.isHeld == false) {
                wifiLock?.acquire()
            }
        } catch (e: Exception) {
            Log.w("MoosyncAndroid", "Failed to acquire WakeLock: ${e.message}")
        }
    }

    private fun releaseWakeLock() {
        try {
            if (wakeLock?.isHeld == true) {
                wakeLock?.release()
            }
            if (wifiLock?.isHeld == true) {
                wifiLock?.release()
            }
        } catch (e: Exception) {
            Log.w("MoosyncAndroid", "Failed to release WakeLock: ${e.message}")
        }
    }

    private fun requestAudioFocus() {
        if (hasAudioFocus) return
        val manager = audioManager ?: return
        val result = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val attrs = AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_MEDIA)
                .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
                .build()
            val req = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
                .setAudioAttributes(attrs)
                .setOnAudioFocusChangeListener(audioFocusChangeListener)
                .build()
            audioFocusRequest = req
            manager.requestAudioFocus(req)
        } else {
            @Suppress("DEPRECATION")
            manager.requestAudioFocus(
                audioFocusChangeListener,
                AudioManager.STREAM_MUSIC,
                AudioManager.AUDIOFOCUS_GAIN
            )
        }
        hasAudioFocus = result == AudioManager.AUDIOFOCUS_REQUEST_GRANTED
    }

    private fun abandonAudioFocus() {
        if (!hasAudioFocus) return
        val manager = audioManager ?: return
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            audioFocusRequest?.let { manager.abandonAudioFocusRequest(it) }
        } else {
            @Suppress("DEPRECATION")
            manager.abandonAudioFocus(audioFocusChangeListener)
        }
        hasAudioFocus = false
    }

    override fun onDestroy() {
        Log.d("MoosyncAndroid", "MoosyncService onDestroy")
        instance = null
        releaseWakeLock()
        abandonAudioFocus()
        mediaSessionHandler.release()
        notificationHandler.release()
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null

    private data class MetadataArgs(
        val title: String?,
        val artistName: String?,
        val albumName: String?,
        val durationMs: Long,
        val thumbnailUri: String?
    )

    private data class PlayerStateArgs(
        val state: Int,
        val positionMs: Long
    )

    companion object {
        const val STATE_STOPPED = 0
        const val STATE_PLAYING = 1
        const val STATE_PAUSED = 2
        const val STATE_LOADING = 3

        @Volatile var instance: MoosyncService? = null
        @Volatile var isTaskRemoved: Boolean = false
        @Volatile var isNotificationActive: Boolean = false
        @Volatile private var pendingMetadata: MetadataArgs? = null
        @Volatile private var pendingPlayerState: PlayerStateArgs? = null
        @Volatile private var pendingRepeatMode: Int? = null

        @JvmStatic
        fun shouldKillApp(taskRemoved: Boolean, notificationActive: Boolean): Boolean {
            return taskRemoved && !notificationActive
        }

        @JvmStatic
        fun onNotificationDismissed() {
            Log.d("MoosyncAndroid", "MoosyncService: onNotificationDismissed")
            isNotificationActive = false
            instance?.checkShouldKillApp()
        }

        @JvmStatic
        fun updateMetadata(
            title: String?,
            artistName: String?,
            albumName: String?,
            durationMs: Long,
            thumbnailUri: String?
        ) {
            val svc = instance
            if (svc == null) {
                Log.w("MoosyncAndroid", "updateMetadata: service not running, caching pending metadata")
                pendingMetadata = MetadataArgs(title, artistName, albumName, durationMs, thumbnailUri)
                return
            }
            pendingMetadata = null
            isNotificationActive = true
            svc.notificationHandler.updateMetadata(title, artistName, albumName)
            svc.mediaSessionHandler.updateMetadata(
                title,
                artistName,
                albumName,
                durationMs,
                thumbnailUri
            ) { bitmap ->
                svc.notificationHandler.updateCover(bitmap)
            }
        }

        @JvmStatic
        fun updatePlayerState(state: Int, positionMs: Long) {
            val svc = instance
            if (svc == null) {
                Log.w("MoosyncAndroid", "updatePlayerState: service not running, caching pending state")
                pendingPlayerState = PlayerStateArgs(state, positionMs)
                return
            }
            pendingPlayerState = null
            svc.mediaSessionHandler.updatePlayerState(state, positionMs)

            when (state) {
                STATE_PLAYING, STATE_LOADING -> {
                    isNotificationActive = true
                    svc.notificationHandler.updatePlayerState(state)
                    svc.acquireWakeLock()
                    if (state == STATE_PLAYING) {
                        svc.requestAudioFocus()
                    }
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                        svc.startForeground(
                            NOTIFICATION_ID,
                            svc.notificationHandler.notification!!,
                            ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK
                        )
                    } else {
                        svc.startForeground(NOTIFICATION_ID, svc.notificationHandler.notification!!)
                    }
                }
                else -> {
                    if (isNotificationActive) {
                        svc.notificationHandler.updatePlayerState(state)
                    }
                    svc.releaseWakeLock()
                }
            }
        }

        @JvmStatic
        fun updateRepeatMode(mode: Int) {
            val svc = instance
            if (svc == null) {
                Log.w("MoosyncAndroid", "updateRepeatMode: service not running, caching pending repeat mode")
                pendingRepeatMode = mode
                return
            }
            pendingRepeatMode = null
            svc.mediaSessionHandler.updateRepeatMode(mode)
            if (isNotificationActive) {
                svc.notificationHandler.updateRepeatMode(mode)
            }
        }

        @JvmStatic
        fun clearNotification() {
            isNotificationActive = false
            pendingMetadata = null
            pendingPlayerState = null
            pendingRepeatMode = null
            val svc = instance
            if (svc != null) {
                svc.releaseWakeLock()
                svc.abandonAudioFocus()
                svc.notificationHandler.clearNotification()
                try {
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
                        svc.stopForeground(STOP_FOREGROUND_REMOVE)
                    } else {
                        @Suppress("DEPRECATION")
                        svc.stopForeground(true)
                    }
                } catch (_: Exception) {}
                svc.stopSelf()
                svc.checkShouldKillApp()
            }
        }
    }
}
