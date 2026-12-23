# Moosync Player (`core/player`)

Audio playback, stream caching, decoding, normalization, and gapless/crossfade orchestration for Moosync.

## Playback Flow

```mermaid
flowchart TD
    UI["UI / User clicks Play"] --> SM["StateManager"]
    SM --> PH["PlayerHandler"]

    subgraph Queue["1. Queue & URL Resolution"]
        PH -->|"updates queue & current track"| PDS["PlayerDataState"]
        PH -->|"loads track"| MP["MuxPlayer"]
        MP -->|"marks active resolution"| SRH["SourceResolverHolder"]
        SRH -.->|"pauses background prefetch"| PFH["PrefetchHandler"]
        SRH -->|"requests playback URL & duration"| EH["ExtensionHandler (e.g. youtube_js)"]
        EH -->|"returns URL (https / .m3u8 / sabr://) + cache_key"| MP
    end

    subgraph Cache["2. Stream & Cache Layer"]
        MP -->|"opens resolved URL"| RPC["RodioPlayerContext"]
        RPC -->|"registers cache_key & opens stream"| DACC["DiskAudioCacheContext (or in-memory fallback)"]
        DACC -->|"creates or attaches session"| CCS["ChunkCacheSession"]

        CCS -->|"dispatches to first matching CacheDownloader"| DL{"DOWNLOADERS"}
        DL -->|"sabr://"| SABR["SabrCacheDownloader (AudioSabrSession)"]
        DL -->|"VOD .m3u8"| HLS["HlsCacheDownloader"]
        DL -->|"http / https"| HTTP["HttpCacheDownloader"]

        SABR -->|"writes chunks"| SCF["SparseCacheFile (Disk .part/.meta or RAM Arc)"]
        HLS -->|"writes concatenated segments"| SCF
        HTTP -->|"writes range/sequential chunks"| SCF

        SCF -->|"zero-copy Arc in RAM or disk read"| CHR["CachedHttpReader"]
    end

    subgraph Decode["3. Decoding & Background Buffering"]
        CHR -->|"fed via custom AVIOContext"| FFM["FFMPEGDecoder (demux + decode + resample to f32)"]
        FFM -->|"pre-decodes ~4s PCM on background thread"| BUF["BufferedSource"]
    end

    subgraph Output["4. Audio Pipeline & Playback"]
        BUF -->|"PCM f32 samples"| NORM["NormalizedSource (ReplayGain / EBU R128)"]
        NORM -->|"wrapped in PrefetchedTrack"| TRANS["GaplessSource / FadeInSource & FadeOutSource"]
        TRANS -->|"appended to active deck"| RPLAY["rodio::Player -> MixerDeviceSink"]
        RPLAY --> OUT["Audio Output Device (AAudio / PipeWire / CoreAudio)"]
    end

    MP -.->|"once active track is playing, triggers next-song prefetch"| PFH
```

## Audio Sink Health, Seek Guard & Recovery

`RodioPlayerContext` owns all mutable audio playback state inside a single `tokio::sync::RwLock<AudioDeck>` (`OutputSink`, `active_player`, `crossfade_control`, `volume`, and `load_generation`). Async `get_player_state()` and `get_volume()` acquire `deck.read().await` instead of blocking Tokio worker threads, while mutations acquire `deck.write().await` (dropping the lock during slow `open_decoder()` / FFmpeg probing and guarding the final swap with `load_generation`).

```mermaid
flowchart TD
    subgraph Disconnect["1. OS Stream Disconnect (AAudio / WASAPI / CoreAudio / ALSA)"]
        ERR["cpal error_callback"] --> FATAL{"Fatal error?"}
        FATAL -->|"DeviceChanged / Xrun / BackendError"| WARN["Log warning (keep sink)"]
        FATAL -->|"DeviceNotAvailable / StreamInvalidated / HostUnavailable"| INV["SinkHealth.mark_invalidated()"]
        INV --> PAUSE["Emit PlayerEvent::Pause(true)"]
        INV --> STATE["get_player_state() -> Stopped"]
    end

    subgraph SeekGuard["2. Guarded seek()"]
        SEEK["RodioPlayerContext::seek(pos)"] --> CHECK{"is_sink_invalidated()?"}
        CHECK -->|"Yes"| FASTFAIL["Return Err(AudioDevice) immediately"]
        CHECK -->|"No"| RACE["spawn_blocking(player.try_seek) raced with wait_invalidated() & 10s timeout"]
        RACE -->|"Ok"| RESTORE["Restore active_player"]
        RACE -->|"Invalidated / Timeout"| DETACH["Mark invalidated, detach dead stream on spawn_blocking, emit Pause(true)"]
    end

    subgraph Recover["3. Position-Preserving Recovery (PlayerHandler)"]
        ACTION["User clicks Play or Seek"] --> ISSTOP{"get_player_state() == Stopped?"}
        ISSTOP -->|"Yes"| POS["Save resume_pos (guard: 0 < pos < duration - 1s)"]
        POS --> REOPEN["set_song_src() -> ensure_sink() drops dead sink & clears in-RAM PrefetchSlot (disk cache preserved)"]
        REOPEN --> RESEEK["Seek to resume_pos (or requested pos) & resume / stay paused"]
    end
```

## Key Boundaries

- **Resolution vs. Prefetch**: `SourceResolverHolder` tracks active resolutions so `PrefetchHandler` yields to the active song and resumes prefetching upcoming tracks once playback starts.
- **Protocol-Agnostic Caching & Decoding**: `FFMPEGDecoder` and `CachedHttpReader` never branch on SABR/HLS/HTTP — `ChunkCacheSession` dispatches through the `CacheDownloader` registry (`SabrCacheDownloader`, `HlsCacheDownloader`, `HttpCacheDownloader`) into `SparseCacheFile` (on disk when caching is enabled, or zero-copy `Arc<Vec<u8>>` in memory when disabled).
- **Non-Blocking Audio Thread**: `BufferedSource` runs `FFMPEGDecoder` on a dedicated background thread (~4s PCM queue) so network/disk I/O and decoding never stall `rodio::Player`'s real-time audio callback.
