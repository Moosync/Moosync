# Taste Explorer (Open-Source ML Recommendations)

Taste Explorer is a **Moosync WASM extension** (`app.moosync.taste_explorer`) that gives you Spotify-style music discovery **without Spotify or YouTube recommenders**.

It learns from your own listening history inside Moosync (what you finish, when you play it, what languages you enjoy, and what you skip), combines open music data from **ListenBrainz**, **MusicBrainz**, and **AcousticBrainz**, and runs a tiny CPU-only machine learning engine to populate your **Explore**, **Autoplay**, and **Taste Mix playlists**.

---

## Option 1 vs Option 3 (Toggleable in Settings)

Open **Moosync → Settings → Extensions → Taste Explorer** to switch modes anytime:

| Setting | Mode | How It Works | Best For |
| --- | --- | --- | --- |
| **Lightweight Metadata Mode = OFF** *(default)* | **Option 1: Audio + Acoustic ML** | Fetches Essentia high-level audio descriptors (energy, danceability, happy/sad/relaxed/party/acoustic/electronic/instrumental/brightness) from AcousticBrainz, estimates them when offline, and passes them through a compact 2-layer residual neural encoder (32 dimensions). | Desktops and modern phones — best sound/vibe matching. |
| **Lightweight Metadata Mode = ON** | **Option 3: Metadata-Lite** | Skips AcousticBrainz audio feature fetches and neural layers completely. Uses fast signed feature hashing (64 dimensions) over genres, tags, language, vibe, artist name, title words, and decade. | Older phones, low-power laptops, or very fast offline clustering. |

---

## Multiple Taste Profiles & Cluster Blending

Your listening history is automatically split into separate **contextual taste profiles**:

- **Time of Day:** `Early Morning` (05:00–08:59), `Morning` (09:00–11:59), `Afternoon` (12:00–16:59), `Evening` (17:00–20:59), `Late Night` (21:00–04:59)
- **Day of Week:** `Weekday` vs `Weekend` (plus exact day profiles like `Friday` or `Sunday`)
- **Energy / Vibe:** `Upbeat`, `Balanced`, `Lowkey`, `Focus`
- **Language:** Individual language profiles (`en`, `hi`, `ja`, `ko`, `es`, `fr`, `de`, `pt`, `zh`, `ar`, `ru`, `ta`, `te`, `pa`, `bn`, ...) detected from explicit metadata, Unicode script, or genre tags
- **Language Mix:** A combined profile when you listen across two or more languages
- **Skip Feedback:** Completed listens push a profile toward what you enjoy; early skips push it *away* from what you don't

When you ask for recommendations or open a Taste Mix playlist, the engine blends the active profiles and runs **K-Means++ clustering** + **Maximal Marginal Relevance (MMR)**:

```mermaid
flowchart LR
    History["Listening History + Skips"] --> Profiles["Contextual Taste Profiles\n(Time, Day, Vibe, Language)"]
    Profiles --> Blend["Blend Active Profiles"]
    Blend --> Clusters["K-Means++ Clustering\n(1-5 Sub-Vibe Clusters)"]
    Clusters --> Candidates["Open Discovery Candidates\n(ListenBrainz + Local Library)"]
    Candidates --> Embed["ML Embedding\n(Option 1 Audio ML or Option 3 Lite)"]
    Embed --> Rank["MMR Diversity + Skip Penalty\n+ Language Mix Quota Balancing"]
    Rank --> Queue["Autoplay Queue / Taste Mix Playlist"]
```

### Dynamic Taste Mix Playlists

Open Moosync's **Playlists** page to see **3 focused mixes tailored to the current time of the week**, each targeting a different vibe:

- **Weekday mornings:** `Morning Upbeat`, `Weekday Focus`, `Language Blend`
- **Weekday afternoons:** `Afternoon Focus`, `Afternoon Groove`, `Discovery Weekly`
- **Weekday evenings:** `Evening Groove`, `Evening Unwind`, `Language Blend`
- **Weekday late nights:** `Late Night Lowkey`, `Midnight Focus`, `Discovery Weekly`
- **Weekend days:** `Weekend Upbeat`, `Weekend Chill`, `Language Blend`
- **Weekend nights:** `Weekend Energy`, `Late Night Lowkey`, `Discovery Weekly`

You can also right-click any **song** or **playlist** and choose **Build Taste Cluster Playlist** / **Generate Matching Taste Mix** to save a real playlist into your Moosync library.

### Autoplay, Favorites & Skip Learning

- **Autoplay priority:** By default (`AUTOPLAY_WEIGHT = 0`), songs you manually play or add to your queue always play first. Autoplay kicks in seamlessly once your playlist or manual queue finishes.
- **Live refresh on queue add:** Adding a song to your queue or choosing **Play Next** records it as a seed and refreshes the upcoming autoplay queue so recommendations adapt to what you just queued.
- **Heart (Favorite) & Skip Song (thumbs-down):** Liking a song saves it to your local `Favorites` playlist and feeds it into your taste profiles as a positive signal. Clicking **Skip Song** removes it from autoplay candidates, records it as explicitly skipped in listening history, and pushes future recommendations away from that vibe.
- **Automatic system timezone:** Moosync passes your device's local timezone offset (`tz_offset_minutes`) directly from the OS clock — no manual timezone setting required.

---

## Performance, Threading & Privacy FAQ

### Can this run while music is playing even though extensions are single-threaded?

**Yes.** The WASM sandbox *inside* the extension is single-threaded, so the extension itself cannot call `std::thread::spawn`. However, Moosync itself is multi-threaded:

- In [extism_context.rs](../../core/extensions/src/context/extism_context.rs), Moosync spawns a dedicated OS thread for each extension call and waits asynchronously.
- Batch HTTP calls (`moosync_edk::http::batch_request_settled`) run in parallel on Moosync's host Tokio thread pool.
- Audio playback (`rodio`) and the Slint UI run on separate threads, so recommendations never stutter your music or freeze buttons.

### Do I need a GPU?

**No.** All vector math, the 2-layer Audio ML encoder, Metadata-Lite feature hashing, K-Means++ clustering, and MMR ranking run purely on CPU in less than a millisecond for typical libraries.

### Does anything run in the background when I'm not using the app?

**No.** There is no daemon, no timer, and no background activity outside Moosync. Every recommendation and Taste Mix playlist runs strictly **on the fly** when you request recommendations, open a Taste Mix playlist, or click a context-menu action.

- When the current song changes (`song_changed`), the extension only appends basic track metadata to a small in-memory list (no network calls, no ML math).
- You can also toggle **Enable ListenBrainz Discovery = OFF** for 100% offline local-library clustering.

### How do newly discovered songs play?

Taste Explorer intentionally does **not** claim playback control (`PLAYBACK_DETAILS`). Local library songs play straight from disk, while newly discovered songs are automatically resolved by Moosync's fallback playback resolver using whichever playback provider extension you already have installed.

---

## Code Reading Guide (For Beginners)

Every file is intentionally short, focused on one job, and heavily commented in plain English. If you're new to Rust or ML, read them in this order:

1. [`src/engine/config.rs`](src/engine/config.rs) — simple enums and settings parsing (`AudioMl` vs `MetadataLite`, vibe, language, exploration).
2. [`src/engine/context.rs`](src/engine/context.rs) — how timestamps turn into `Morning`/`Late Night` and `Weekday`/`Weekend`, plus vibe and language detection.
3. [`src/engine/features.rs`](src/engine/features.rs) — what an embedding vector is, cosine similarity, the 2-layer Audio ML encoder (Option 1), and Metadata-Lite feature hashing (Option 3).
4. [`src/engine/profiles.rs`](src/engine/profiles.rs) — grouping plays and skips into separate taste profiles with recency decay.
5. [`src/engine/clustering.rs`](src/engine/clustering.rs) — blending profiles and running deterministic K-Means++.
6. [`src/engine/ranker.rs`](src/engine/ranker.rs) — scoring candidates, penalizing skipped vibes, balancing language mixes, and picking diverse tracks with MMR.
7. [`src/engine/discovery.rs`](src/engine/discovery.rs) — building URLs and parsing JSON for ListenBrainz, MusicBrainz, and AcousticBrainz.
8. [`src/preferences_ui.rs`](src/preferences_ui.rs), [`src/playlists.rs`](src/playlists.rs), [`src/host_bridge.rs`](src/host_bridge.rs), and [`src/lib.rs`](src/lib.rs) — the thin glue connecting the engine to Moosync's Extension SDK.

---

## Smart Playlist Creator & Cold-Start Fallback

Open **Playlists → Smart Playlist** (or right-click on the Playlists page) to build a custom playlist on the fly from:

- **Mood / Energy** (`Auto`, `Upbeat`, `Balanced`, `Lowkey`, `Focus`)
- **Language(s)** (for example `en, hi, pa, ja`)
- **Type of Music / Genres** (for example `synthwave, indie pop, lo-fi, acoustic`)
- **Based on Song(s)** (optional, e.g. `Roses - The Chainsmokers, Morni`)

When your listening history is still small (fewer than 3 logged plays), Taste Explorer automatically uses the same approach as a **cold-start fallback**: it combines your **Target Energy / Vibe**, **Preferred Languages**, **Preferred Music Types / Genres** (configurable in Settings → Extensions), MusicBrainz tag search, and up to 2 songs from your library so fresh installs still get relevant mixes.

---

## Build, Test & Install

From the `Moosync/` directory:

```bash
# Build the WASM extension + manifest.pb + installable .msxt package
bazel build //extensions/taste_explorer:taste_explorer

# Run fast native unit tests for the ML engine
bazel test //extensions/taste_explorer:taste_explorer_engine_test

# Run end-to-end integration tests loading the real compiled WASM module
bazel test //extensions/taste_explorer:taste_explorer_wasm_test
```

To install it in Moosync, open **Settings → Extensions → Install local extension** and select the generated `.msxt` package under `bazel-bin/extensions/taste_explorer/`.

> **Tip:** Always pass `-c opt` consistently to Bazel (`bazel build -c opt ...` / `bazel run -c opt ...`). Switching between default `fastbuild` and `-c opt` invalidates Bazel's cache and forces native dependencies like `ffmpeg` and `openssl` to rebuild; keeping `-c opt` makes subsequent builds incremental and fast.
