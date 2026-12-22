package app.moosync.android.scanner

import android.content.Context
import android.net.Uri
import android.os.Environment
import android.util.Log
import moosync.types.AndroidScanner.ScanRequest
import moosync.types.AndroidScanner.ScanResult

object MediaScanner {
    private const val TAG = "MoosyncScanner"

    @JvmStatic
    fun openContentFd(context: Context, uriStr: String): Int {
        return try {
            context.contentResolver.openFileDescriptor(Uri.parse(uriStr), "r")?.detachFd() ?: -1
        } catch (t: Throwable) {
            Log.e(TAG, "openContentFd failed for $uriStr", t)
            -1
        }
    }

    @JvmStatic
    fun scanMedia(context: Context, requestBytes: ByteArray): ByteArray {
        val request = ScanRequest.parseFrom(requestBytes)
        Log.i(TAG, "scanMedia: scanDirs=${request.scanDirsList}, excludeDirs=${request.excludeDirsList}")
        val mediaStoreFilter = PathFilter(request.scanDirsList, request.excludeDirsList)
        val dirScanDirs = request.scanDirsList.ifEmpty { defaultAndroidMusicDirs() }
        val dirFilter = PathFilter(dirScanDirs, request.excludeDirsList)
        val artistSplit = request.artistSplit
        val minDurationMs = minDurationMsFromRequest(request)

        val songsByPath = linkedMapOf<String, moosync.types.Songs.Song>()
        for (song in SongScanner.scan(context, mediaStoreFilter, request.thumbnailDir, artistSplit, minDurationMs)) {
            songsByPath[song.song.path] = song
        }
        for (song in SongScanner.scanDirectories(dirFilter, request.thumbnailDir, artistSplit, songsByPath.keys, context, minDurationMs)) {
            songsByPath.putIfAbsent(song.song.path, song)
        }

        val playlists = PlaylistScanner.scan(dirFilter)
        Log.i(TAG, "scanMedia: found ${songsByPath.size} songs, ${playlists.size} playlists")

        return ScanResult.newBuilder()
            .addAllSongs(songsByPath.values)
            .addAllPlaylists(playlists)
            .build()
            .toByteArray()
    }

    @JvmStatic
    fun scanDirectories(requestBytes: ByteArray): ByteArray {
        val request = ScanRequest.parseFrom(requestBytes)
        val filter = PathFilter(request.scanDirsList, request.excludeDirsList)
        val artistSplit = request.artistSplit
        val minDurationMs = minDurationMsFromRequest(request)

        val songs = SongScanner.scanDirectories(
            filter = filter,
            thumbnailDir = request.thumbnailDir,
            artistSplit = artistSplit,
            minDurationMs = minDurationMs
        )
        val playlists = PlaylistScanner.scan(filter)

        return ScanResult.newBuilder()
            .addAllSongs(songs)
            .addAllPlaylists(playlists)
            .build()
            .toByteArray()
    }

    private fun minDurationMsFromRequest(request: ScanRequest): Long {
        val secs = if (request.hasMinSongDurationSecs()) {
            request.minSongDurationSecs.coerceAtLeast(0L)
        } else {
            SongScanner.DEFAULT_MIN_SONG_DURATION_SECS
        }
        return secs * 1000L
    }

    private fun defaultAndroidMusicDirs(): List<String> {
        return try {
            val musicDir = Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_MUSIC)
            if (musicDir != null) listOf(musicDir.absolutePath) else emptyList()
        } catch (_: Throwable) {
            emptyList()
        }
    }
}
