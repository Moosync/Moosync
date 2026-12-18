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

## Key Boundaries

- **Resolution vs. Prefetch**: `SourceResolverHolder` tracks active resolutions so `PrefetchHandler` yields to the active song and resumes prefetching upcoming tracks once playback starts.
- **Protocol-Agnostic Caching & Decoding**: `FFMPEGDecoder` and `CachedHttpReader` never branch on SABR/HLS/HTTP — `ChunkCacheSession` dispatches through the `CacheDownloader` registry (`SabrCacheDownloader`, `HlsCacheDownloader`, `HttpCacheDownloader`) into `SparseCacheFile` (on disk when caching is enabled, or zero-copy `Arc<Vec<u8>>` in memory when disabled).
- **Non-Blocking Audio Thread**: `BufferedSource` runs `FFMPEGDecoder` on a dedicated background thread (~4s PCM queue) so network/disk I/O and decoding never stall `rodio::Player`'s real-time audio callback.
