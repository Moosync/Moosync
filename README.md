<img align="left" width="130" height="130" src="extras/banner_logo.png" alt="moosync logo">

# This is a fork of the moosync repository. The original repository can be found at https://github.com/Moosync/moosync. 
meant to support macos, and ios

# Moosync

[![All Contributors](https://img.shields.io/badge/all_contributors-3-orange.svg?style=flat-square)](#contributors-) ![Release](https://github.com/Moosync/moosync-tauri/actions/workflows/build.yaml/badge.svg) [![Discord](https://img.shields.io/badge/Moosync-%237289DA.svg?style=fsocial&logo=discord&logoColor=white)](https://discord.gg/HsbqbRune3) [![Crowdin](https://badges.crowdin.net/moosync/localized.svg)](https://crowdin.com/project/moosync)

<p align="center"><b>Help up translate the project at <a href="https://crwd.in/moosync">Crowdin</a></b></p>

<br/>

#### Moosync is a customizable desktop music player with a clean interface

## Features

- Play audio files on your desktop.
- Seamlessly integrate your Spotify songs.
- Lyrics fetch support
- Scrobble your tracks on LastFM.
- Get music recommendations directly from Spotify and LastFM
- Local ML music discovery via the [Taste Explorer extension](extensions/taste_explorer/README.md) (Option 1 Audio ML + toggleable Option 3 Metadata-Lite, multi-profile clustering, no Spotify/YouTube recommender needed)
- Mix and match songs from different providers in a single playlist
- [LAN Sync](#lan-sync): keep playlists, listening history, recommendation data and settings (including extension logins) in sync across your devices on the same network, and hand over what's playing with one tap
- Easy to use interface
- Customizable theme engine
- Develop own apps on top of Moosync Extension API
- Available on Windows, Linux, macOS, Android, and iOS

## Moosync on iPhone

The iOS app shares its code and interface with the Android app. You need a Mac with Xcode, and a development provisioning profile that covers `app.moosync.ios` (Xcode's team wildcard profile works) and lists your iPhone. Free Apple Developer signing works without paid multicast or background-execution entitlements.

```bash
bazel run --config=ios_arm64 -c opt //package/ios:install -- "<device name or UDID>"
```

- Copy music into the **Moosync** folder in the Files app, or add folders in the app's settings.
- Use `--config=ios_sim_arm64` with `bazel build //package/ios:app` for the simulator.
- iOS does not let apps run other programs, so extensions that ship their own executables do not work. All others run in the Wasmtime interpreter with iOS-safe memory/GC limits.
- Disconnecting headphones pauses playback automatically via `AVAudioSession` route-change handling.
- The Now Playing screen includes **Favorite**, **Skip Song**, and **Devices** handoff controls, and the Queue and mini player include the **Devices** button.
- Remote artwork URLs are stored portably in the library database (instead of machine-local cache paths) and missing covers fall back to song artwork while re-fetching automatically.

## LAN Sync

LAN Sync keeps several Moosync installs (desktop, iOS, and Android; any number of them) in sync over your local network. Nothing goes through the internet or a cloud service, and sync runs **while the app is open in the foreground** (and on iOS, also while music is actively playing in the background).

### Setting it up

1. Open **Settings → LAN Sync** on both devices and turn on **Enable LAN Sync**.
2. On one device, press **Show pairing code**. A QR code and a `moosync://lan-sync/pair?...` link appear.
3. On the other device, either scan the QR code with the phone's camera (it opens Moosync through the `moosync://` link), or paste the link into **Pair with a code** and press **Pair**.
4. The devices pair and immediately run a first sync. To add more devices, scan the same code again: it stays valid for 10 minutes and can pair several devices. Every pair of devices gets its own key.

### What is synced

| Data | How |
| --- | --- |
| Playlists (name, description, cover, songs and their order) | The newer version wins. Songs from extensions (Spotify, YouTube, ...) are copied with their metadata. Local files are matched on the other device by file hash, or by title and duration; songs that aren't found there are remembered and come back if the playlist returns to a device that has them. |
| Listening history and play counts used by recommendations and the Taste Explorer extension | Each listening session is sent once and added on the other device, so nothing is overwritten or counted twice. |
| Settings, including extension settings and logins (tokens and other secure values) | The newer value wins. Secure values are decrypted on the sending device, travel inside the encrypted connection, and are encrypted again with the receiving device's own key store. |

**Not synced:** settings that only make sense on one device (music folders, scan settings, cache and artwork paths, start-on-boot, tray and title bar options, log settings, the active theme and anything that only exists on one platform), installed extension and theme files, and caches.

### Only changes are sent

Every change is recorded in a local change log. Each device remembers how far it has synced with each other device, and a sync only compares and transfers what changed since then. Large libraries are sent in batches.

### Which version wins

- Changed on one device only: that version is copied.
- Changed on both devices: the newer change wins.
- Changed on both devices close together (within the **Conflict window**, 120 seconds by default): Moosync asks which version to keep, per item, with **Keep all mine / Keep all theirs** shortcuts. Closing the prompt cancels the sync without changing anything; it is retried later.
- Playlists that existed on both devices before they were first paired are merged, so no songs are lost.

"Newer" uses each device's clock, so keep automatic time enabled on your devices.

### Large syncs

When a sync has many changes (300 or more items, or about 2 MB), both devices show a popup with progress that blocks the app until the sync finishes. Small syncs run quietly in the background.

### Automatic sync

With **Sync automatically** on, devices sync on their own while open in the foreground (or while music is playing in the background on iOS). Small automatic syncs run quietly without per-sync toast popups. Turn it off to sync only with **Sync now**.

### Sending now playing

Tap the **Devices** button in the player (desktop bottom bar, iOS mini player, or iOS Now Playing) or in the **Queue** header to see paired devices that are currently online. Pressing **Play on this device** transfers the queue, autoplay queue, and repeat mode to that device, pauses the sender, clears stale playback URL/audio caches on the receiver, and starts the song from the beginning (`0:00`). This only happens when you press the button.

### Network requirements and security

- Both devices must be on the same local network, for example the same Wi-Fi (a phone on Wi-Fi and a desktop on Ethernet behind the same router works too).
- Devices discover each other via **Bonjour / mDNS (`_moosync._tcp`)** (native Apple Bonjour on macOS and iOS with no paid multicast entitlement required, and an mDNS wire fallback on Windows, Linux, and Android) and sync over TCP port **47616** (another port if that one is taken). Allow these in your firewall if it asks, on private networks only.
- Some public, guest or office Wi-Fi networks isolate devices from each other ("client" or "AP isolation"). LAN Sync cannot work there.
- Connections from public IP addresses are refused, and only paired devices can sync. All traffic is encrypted and authenticated (ChaCha20-Poly1305 with per-session keys derived with BLAKE3). Pairing codes expire after 10 minutes. **Forget** removes a device and its key.
- Sync runs while Moosync is open in the foreground on desktop, iOS, and Android; on iOS, it also keeps running while music is playing in the background and stops automatically shortly after playback pauses.

### Building

LAN Sync adds the `qrcode` crate. The first build after pulling has to refresh `Cargo.lock` and `crates.lock`:

```bash
CARGO_BAZEL_REPIN=1 bazel build //core/lan_sync
```

## Links

[Official website](https://moosync.app) |
[Downloads](#releases) |
[Discord](https://discord.gg/HsbqbRune3)
[Crowdin](https://crwd.in/moosync)

## Releases

You may download the latest release from [Official website](https://moosync.app) or from [GitHub Releases](https://github.com/Moosync/moosync-tauri/releases)

### Package managers

TODO

## Any questions?

Checkout the [Official Wiki](https://moosync.app/wiki/) on [moosync.app](https://moosync.app/wiki/) or on [GitHub](https://github.com/Moosync/Moosync/wiki).

For any further questions you may join us on [Discord](https://discord.gg/HsbqbRune3)

## Screenshots

TODO

## Building from source

TODO

## Contributors ✨

Thanks goes to these wonderful people ([emoji key](https://allcontributors.org/docs/en/emoji-key)):

<!-- ALL-CONTRIBUTORS-LIST:START - Do not remove or modify this section -->
<!-- prettier-ignore-start -->
<!-- markdownlint-disable -->
<table>
  <tr>
    <td align="center"><a href="https://github.com/Mercyssh"><img src="https://avatars.githubusercontent.com/u/41297391?v=4?s=100" width="100px;" alt=""/><br /><sub><b>Ohm</b></sub></a><br /><a href="#design-Mercyssh" title="Design">🎨</a></td>
    <td align="center"><a href="http://androbuddy.github.io/studio-wingress"><img src="https://avatars.githubusercontent.com/u/28799675?v=4?s=100" width="100px;" alt=""/><br /><sub><b>Anirudh</b></sub></a><br /><a href="#design-AndroBuddy" title="Design">🎨</a></td>
    <td align="center"><a href="https://github.com/Ovenoboyo"><img src="https://avatars.githubusercontent.com/u/36789504?v=4?s=100" width="100px;" alt=""/><br /><sub><b>Sahil Gupte</b></sub></a><br /><a href="https://github.com/Moosync/Moosync/commits?author=Ovenoboyo" title="Code">💻</a></td>
  </tr>
</table>

<!-- markdownlint-restore -->
<!-- prettier-ignore-end -->

<!-- ALL-CONTRIBUTORS-LIST:END -->

This project follows the [all-contributors](https://github.com/all-contributors/all-contributors) specification. Contributions of any kind welcome!

## Donations

| Cryptocurrency | Address |
| --- | --- |
| Bitcoin (BTC) | bc1qhcywctcy4exkcdd726d2lxkwaluqwgym0ynf9j |
| Ethereum (ETH)| 0x0AFaCe6031e2fBe54D2fBF493310C0f5C3Cef677 |
| Dogecoin (DOGE) | bc1qhcywctcy4exkcdd726d2lxkwaluqwgym0ynf9j |
| Litecoin (LTC) | LLkim24N5yduBbXiFaLMbUeUwmyZ9VUQt7 |
| Polygon (MATIC) | 0x0AFaCe6031e2fBe54D2fBF493310C0f5C3Cef677 |
| Tether USD (USDT) | 0x0AFaCe6031e2fBe54D2fBF493310C0f5C3Cef677 |
| USD coin (USDC) | 0x0AFaCe6031e2fBe54D2fBF493310C0f5C3Cef677 |

## TODO
- Preferences
  - Clear queue before adding playlist
- System theme fetch
- Optimize cloning in leptos
- Optimize DB queries
- clear thumbnails on song removal
- remove songs on path removal

- hide everything technical
- settings is 3/4th of the width
- song paths have alternating light-dark colors
- song paths icons shuold be everywhere
- multi-select tooltip on selecting one song on cursor (first n times)
- change add to queue icon
- Show a not logged in prompt in search (opens up spotify login flow)
- ^ do this everywhere theres a spotify tab
- Show accounts icon on right-most
- artists as circle
- overhaul search artists
- If loading takes more than n-secs (show popup)
- change sort icon (filter icon)
- add ascending/descending under filter
- show lyrics button
- Rename handleCustomRequest to handleStreamRequest or something sensible

- Disable support for user installed extensions
- Titles to releases / more details
- Plugin repos for extensions
- Support headers in custom requests
