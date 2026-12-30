//! Pure-Rust protocol helpers for Spotify's web-player API (SpotAPI-style).
//!
//! Zero networking or Moosync host calls live here so TOTP generation, cookie
//! normalization, bundle scraping, and Pathfinder JSON parsing can all be
//! unit-tested natively and compiled cleanly to WASM.

use std::collections::HashMap;

#[cfg(target_arch = "wasm32")]
use moosync_edk::serde_json::Value;
#[cfg(not(target_arch = "wasm32"))]
use serde_json::Value;

#[cfg(test)]
#[path = "protocol_test.rs"]
mod protocol_test;

pub const LIKED_SONGS_PLAYLIST_ID: &str = "liked_songs";

/// Metadata for a synced Spotify playlist.
#[derive(Debug, Clone, PartialEq)]
pub struct SpotifyPlaylistMeta {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub cover_url: Option<String>,
    pub song_count: u32,
}

/// Metadata for a track inside a Spotify playlist or Liked Songs.
#[derive(Debug, Clone, PartialEq)]
pub struct SpotifyTrackMeta {
    pub id: String,
    pub title: String,
    pub artists: Vec<String>,
    pub album: Option<String>,
    pub cover_url: Option<String>,
    pub duration_ms: u64,
}

/// Decodes Spotify's obfuscated web-player TOTP secret string into ASCII digits
/// matching `spotapi._protocol.totp.decode_secret`.
pub fn decode_totp_secret(secret: &str) -> Vec<u8> {
    let mut digits = String::new();
    for (index, ch) in secret.chars().enumerate() {
        let code = (ch as u32) ^ (((index as u32) % 33) + 9);
        digits.push_str(&code.to_string());
    }
    digits.into_bytes()
}

/// Computes a standard SHA-1 digest (RFC 3174) with zero external crates.
fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h0: u32 = 0x6745_2301;
    let mut h1: u32 = 0xEFCD_AB89;
    let mut h2: u32 = 0x98BA_DCFE;
    let mut h3: u32 = 0x1032_5476;
    let mut h4: u32 = 0xC3D2_E1F0;

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0x00);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.chunks_exact(64) {
        let mut w = [0u32; 80];
        for (i, word) in w.iter_mut().take(16).enumerate() {
            let offset = i * 4;
            *word = u32::from_be_bytes([
                chunk[offset],
                chunk[offset + 1],
                chunk[offset + 2],
                chunk[offset + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }

        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDCu32),
                _ => (b ^ c ^ d, 0xCA62_C1D6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut out = [0u8; 20];
    out[0..4].copy_from_slice(&h0.to_be_bytes());
    out[4..8].copy_from_slice(&h1.to_be_bytes());
    out[8..12].copy_from_slice(&h2.to_be_bytes());
    out[12..16].copy_from_slice(&h3.to_be_bytes());
    out[16..20].copy_from_slice(&h4.to_be_bytes());
    out
}

/// Computes HMAC-SHA1 (RFC 2104).
fn hmac_sha1(key: &[u8], message: &[u8]) -> [u8; 20] {
    const BLOCK_SIZE: usize = 64;
    let mut key_block = [0u8; BLOCK_SIZE];
    if key.len() > BLOCK_SIZE {
        let hashed = sha1(key);
        key_block[..20].copy_from_slice(&hashed);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }

    let mut ipad = [0x36u8; BLOCK_SIZE];
    let mut opad = [0x5Cu8; BLOCK_SIZE];
    for i in 0..BLOCK_SIZE {
        ipad[i] ^= key_block[i];
        opad[i] ^= key_block[i];
    }

    let mut inner = Vec::with_capacity(BLOCK_SIZE + message.len());
    inner.extend_from_slice(&ipad);
    inner.extend_from_slice(message);
    let inner_hash = sha1(&inner);

    let mut outer = Vec::with_capacity(BLOCK_SIZE + 20);
    outer.extend_from_slice(&opad);
    outer.extend_from_slice(&inner_hash);
    sha1(&outer)
}

/// Generates a zero-padded RFC 6238 SHA-1 TOTP code.
pub fn generate_totp(secret_bytes: &[u8], timestamp_secs: u64, step: u64, digits: u32) -> String {
    let counter = timestamp_secs / step.max(1);
    let digest = hmac_sha1(secret_bytes, &counter.to_be_bytes());
    let offset = (digest[19] & 0x0F) as usize;
    let binary = ((u32::from(digest[offset]) & 0x7F) << 24)
        | (u32::from(digest[offset + 1]) << 16)
        | (u32::from(digest[offset + 2]) << 8)
        | u32::from(digest[offset + 3]);
    let modulus = 10u64.pow(digits);
    let code = u64::from(binary) % modulus;
    format!("{code:0width$}", width = digits as usize)
}

/// Decodes standard Base64 (ignoring ASCII whitespace).
pub fn decode_base64(input: &str) -> Option<Vec<u8>> {
    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }

    let cleaned: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let mut out = Vec::with_capacity(cleaned.len() * 3 / 4);
    for chunk in cleaned.chunks(4) {
        if chunk.len() < 2 {
            break;
        }
        let a = val(chunk[0])?;
        let b = val(chunk[1])?;
        out.push((a << 2) | (b >> 4));
        if chunk.len() >= 3 && chunk[2] != b'=' {
            let c = val(chunk[2])?;
            out.push((b << 4) | (c >> 2));
            if chunk.len() >= 4 && chunk[3] != b'=' {
                let d = val(chunk[3])?;
                out.push((c << 6) | d);
            }
        }
    }
    Some(out)
}

/// Normalizes either a raw `sp_dc` token or a full browser `Cookie:` header.
pub fn normalize_sp_dc_cookie(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if !trimmed.contains('=') {
        return Some(trimmed.to_string());
    }
    for part in trimmed.split(';') {
        if let Some((name, value)) = part.trim().split_once('=') {
            if name.trim() == "sp_dc" {
                let cleaned = value.trim();
                if !cleaned.is_empty() {
                    return Some(cleaned.to_string());
                }
            }
        }
    }
    None
}

/// Parses comma- or newline-separated Spotify playlist URLs, URIs, or raw IDs.
pub fn parse_public_playlist_ids(raw: &str) -> Vec<String> {
    let mut ids = Vec::new();
    for entry in raw.split([',', '\n', '\r']) {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            continue;
        }
        let candidate = if let Some(rest) = trimmed.strip_prefix("spotify:playlist:") {
            rest
        } else if let Some(idx) = trimmed.find("/playlist/") {
            &trimmed[idx + "/playlist/".len()..]
        } else {
            trimmed
        };
        let id_end = candidate
            .find(|c: char| !c.is_ascii_alphanumeric())
            .unwrap_or(candidate.len());
        let id = &candidate[..id_end];
        if id.len() >= 10 && !ids.iter().any(|existing| existing == id) {
            ids.push(id.to_string());
        }
    }
    ids
}

/// Extracts `(client_version, build_version)` from `open.spotify.com` HTML.
pub fn extract_app_server_config(html: &str) -> Option<(String, String)> {
    const TAG: &str = r#"<script id="appServerConfig" type="text/plain">"#;
    let start = html.find(TAG)? + TAG.len();
    let end = html[start..].find("</script>")? + start;
    let decoded = decode_base64(html[start..end].trim())?;
    let text = String::from_utf8(decoded).ok()?;
    let json: Value = parse_json(&text)?;
    let client_version = json.get("clientVersion")?.as_str()?.to_string();
    let build_version = json
        .get("buildVersion")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    Some((client_version, build_version))
}

/// Extracts web-player JavaScript bundle URLs from `open.spotify.com` HTML.
pub fn extract_web_player_js_urls(html: &str) -> Vec<String> {
    const PREFIX: &str = "https://open.spotifycdn.com/cdn/build/web-player/";
    let mut urls = Vec::new();
    let mut search_from = 0;
    while let Some(rel) = html[search_from..].find(PREFIX) {
        let start = search_from + rel;
        let rest = &html[start..];
        let end = rest
            .find(|c: char| matches!(c, '"' | '\'' | ' ' | '\n' | '\r' | '<' | '>'))
            .unwrap_or(rest.len());
        let url = &rest[..end];
        if url.ends_with(".js") && !urls.iter().any(|existing| existing == url) {
            urls.push(url.to_string());
        }
        search_from = start + end;
    }
    urls
}

/// Finds the highest-versioned `{secret:"...",version:NN}` pair in a JS bundle.
pub fn extract_totp_secret(js_source: &str) -> Option<(String, u32)> {
    let mut best: Option<(String, u32)> = None;
    let mut pos = 0;
    while let Some(rel) = js_source[pos..].find("secret:") {
        let after_secret = &js_source[pos + rel + "secret:".len()..];
        pos += rel + "secret:".len();
        let trimmed = after_secret.trim_start();
        let Some(quote) = trimmed.chars().next().filter(|c| *c == '"' || *c == '\'') else {
            continue;
        };
        let content = &trimmed[1..];
        let Some(secret_end) = content.find(quote) else {
            continue;
        };
        let secret = &content[..secret_end];
        let tail = &content[secret_end + 1..];
        let window = &tail[..tail.len().min(64)];
        let Some(ver_idx) = window.find("version:") else {
            continue;
        };
        let ver_str = window[ver_idx + "version:".len()..].trim_start();
        let digits_len = ver_str
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(ver_str.len());
        if digits_len == 0 {
            continue;
        }
        let Ok(version) = ver_str[..digits_len].parse::<u32>() else {
            continue;
        };
        if best
            .as_ref()
            .is_none_or(|(_, best_ver)| version > *best_ver)
        {
            best = Some((secret.to_string(), version));
        }
    }
    best
}

/// Extracts persisted GraphQL operation hashes (`"opName","query","<64-hex>"`)
/// from a Spotify web-player JS bundle.
pub fn extract_query_hashes(js_source: &str) -> HashMap<String, String> {
    let mut hashes = HashMap::new();
    for marker in [r#"","query",""#, r#"","mutation",""#] {
        let mut pos = 0;
        while let Some(rel) = js_source[pos..].find(marker) {
            let marker_start = pos + rel;
            let hash_start = marker_start + marker.len();
            pos = hash_start;
            let hash_slice = &js_source[hash_start..];
            if hash_slice.len() < 65 {
                continue;
            }
            let candidate_hash = &hash_slice[..64];
            if hash_slice.as_bytes()[64] != b'"'
                || !candidate_hash.bytes().all(|b| b.is_ascii_hexdigit())
            {
                continue;
            }
            let prefix = &js_source[..marker_start];
            let Some(op_start) = prefix.rfind('"') else {
                continue;
            };
            let op_name = &prefix[op_start + 1..];
            if !op_name.is_empty() && op_name.len() <= 96 {
                hashes.insert(op_name.to_string(), candidate_hash.to_ascii_lowercase());
            }
        }
    }
    hashes
}

fn parse_json(text: &str) -> Option<Value> {
    #[cfg(target_arch = "wasm32")]
    {
        moosync_edk::serde_json::from_str(text).ok()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        serde_json::from_str(text).ok()
    }
}

fn best_cover_url(value: &Value) -> Option<String> {
    if let Some(sources) = value.get("sources").and_then(Value::as_array) {
        if let Some(url) = sources
            .iter()
            .filter_map(|src| {
                let url = src.get("url")?.as_str()?;
                let width = src.get("width").and_then(Value::as_u64).unwrap_or(0);
                Some((width, url))
            })
            .max_by_key(|(width, _)| *width)
            .map(|(_, url)| url.to_string())
        {
            return Some(url);
        }
    }
    if let Some(items) = value.get("items").and_then(Value::as_array) {
        for item in items {
            if let Some(url) = best_cover_url(item) {
                return Some(url);
            }
        }
    }
    None
}

fn playlist_id_from_uri(uri: &str) -> Option<String> {
    let trimmed = uri.trim();
    if let Some(id) = trimmed.strip_prefix("spotify:playlist:") {
        return (!id.is_empty()).then(|| id.to_string());
    }
    None
}

/// Parses playlists out of a Pathfinder `libraryV3` response.
pub fn parse_library_v3_playlists(json: &Value) -> Vec<SpotifyPlaylistMeta> {
    let Some(items) = json
        .pointer("/data/me/libraryV3/items")
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let mut playlists = Vec::new();
    for entry in items {
        let Some(item) = entry.get("item") else {
            continue;
        };
        let Some(data) = item.get("data") else {
            continue;
        };
        let type_name = data.get("__typename").and_then(Value::as_str).unwrap_or("");
        if type_name != "Playlist" && type_name != "PseudoPlaylist" {
            continue;
        }
        let uri = data
            .get("uri")
            .or_else(|| item.get("_uri"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let Some(id) = playlist_id_from_uri(uri) else {
            continue;
        };
        let name = data
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("Spotify Playlist")
            .to_string();
        let description = data
            .get("description")
            .and_then(Value::as_str)
            .filter(|d| !d.is_empty())
            .map(str::to_string);
        let cover_url = data.get("images").and_then(best_cover_url);
        let song_count = data
            .pointer("/content/totalCount")
            .and_then(Value::as_u64)
            .unwrap_or(0) as u32;
        playlists.push(SpotifyPlaylistMeta {
            id,
            name,
            description,
            cover_url,
            song_count,
        });
    }
    playlists
}

/// Parses metadata for a single playlist from `fetchPlaylistMetadata`.
pub fn parse_playlist_metadata(json: &Value, fallback_id: &str) -> Option<SpotifyPlaylistMeta> {
    let playlist = json.pointer("/data/playlistV2")?;
    let id = playlist
        .get("uri")
        .and_then(Value::as_str)
        .and_then(playlist_id_from_uri)
        .unwrap_or_else(|| fallback_id.to_string());
    let name = playlist
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("Spotify Playlist")
        .to_string();
    let description = playlist
        .get("description")
        .and_then(Value::as_str)
        .filter(|d| !d.is_empty())
        .map(str::to_string);
    let cover_url = playlist.get("images").and_then(best_cover_url);
    let song_count = playlist
        .pointer("/content/totalCount")
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    Some(SpotifyPlaylistMeta {
        id,
        name,
        description,
        cover_url,
        song_count,
    })
}

fn parse_track_node(track: &Value, fallback_uri: Option<&str>) -> Option<SpotifyTrackMeta> {
    let uri = track
        .get("uri")
        .and_then(Value::as_str)
        .or(fallback_uri)
        .unwrap_or("");
    let id = uri
        .strip_prefix("spotify:track:")
        .or_else(|| track.get("id").and_then(Value::as_str))
        .unwrap_or("")
        .to_string();
    if id.is_empty() {
        return None;
    }
    let title = track.get("name").and_then(Value::as_str)?.to_string();
    let artists: Vec<String> = track
        .pointer("/artists/items")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    item.pointer("/profile/name")
                        .or_else(|| item.get("name"))
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default();
    let album = track
        .pointer("/albumOfTrack/name")
        .and_then(Value::as_str)
        .map(str::to_string);
    let cover_url = track
        .pointer("/albumOfTrack/coverArt")
        .and_then(best_cover_url);
    let duration_ms = track
        .pointer("/trackDuration/totalMilliseconds")
        .or_else(|| track.pointer("/duration/totalMilliseconds"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    Some(SpotifyTrackMeta {
        id,
        title,
        artists,
        album,
        cover_url,
        duration_ms,
    })
}

/// Parses tracks and optional next offset from `fetchPlaylistContents`.
pub fn parse_playlist_contents(json: &Value) -> (Vec<SpotifyTrackMeta>, Option<usize>) {
    let Some(content) = json.pointer("/data/playlistV2/content") else {
        return (Vec::new(), None);
    };
    let tracks = content
        .get("items")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let fallback_uri = item
                        .pointer("/itemV2/_uri")
                        .or_else(|| item.pointer("/itemV2/uri"))
                        .and_then(Value::as_str);
                    item.pointer("/itemV2/data")
                        .or_else(|| item.get("track"))
                        .and_then(|node| parse_track_node(node, fallback_uri))
                })
                .collect()
        })
        .unwrap_or_default();
    let next_offset = compute_next_offset(content);
    (tracks, next_offset)
}

/// Parses tracks and optional next offset from `fetchLibraryTracks`.
pub fn parse_library_tracks(json: &Value) -> (Vec<SpotifyTrackMeta>, Option<usize>) {
    let Some(content) = json.pointer("/data/me/library/tracks") else {
        return (Vec::new(), None);
    };
    let tracks = content
        .get("items")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let fallback_uri = item
                        .pointer("/track/_uri")
                        .or_else(|| item.pointer("/track/uri"))
                        .and_then(Value::as_str);
                    item.pointer("/track/data")
                        .or_else(|| item.get("track"))
                        .and_then(|node| parse_track_node(node, fallback_uri))
                })
                .collect()
        })
        .unwrap_or_default();
    let next_offset = compute_next_offset(content);
    (tracks, next_offset)
}

fn compute_next_offset(page: &Value) -> Option<usize> {
    if let Some(next) = page.pointer("/pagingInfo/nextOffset") {
        return next.as_u64().map(|n| n as usize);
    }
    let total = page
        .get("totalCount")
        .or_else(|| page.get("totalLength"))
        .and_then(Value::as_u64)?;
    let offset = page
        .pointer("/pagingInfo/offset")
        .or_else(|| page.get("offset"))
        .and_then(Value::as_u64)?;
    let limit = page
        .pointer("/pagingInfo/limit")
        .or_else(|| page.get("limit"))
        .and_then(Value::as_u64)?;
    if limit == 0 {
        return None;
    }
    let next = offset + limit;
    (next < total).then_some(next as usize)
}
