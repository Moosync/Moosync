#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::{
    fs,
    io::{Cursor, Read},
    path::{Path, PathBuf},
};

use ar::Archive as ArArchive;
use lzma_rust2::XzReader;
use reqwest::Client;
use roxmltree::Document;
use sha2::{Digest, Sha512};
use tar::Archive as TarArchive;
use tracing::warn;
use zip::ZipArchive;

use super::{WidevineError, locator::cdm_filename};

const CRX3_MAGIC: &[u8; 4] = b"Cr24";
const CRX3_VERSION: u32 = 3;
const CHROME_ARM64_DEB_URL: &str =
    "https://dl.google.com/linux/direct/google-chrome-stable_current_arm64.deb";

/// Metadata parsed from Mozilla's GMP update XML pointing to Google's signed
/// `.crx3`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GmpPackageInfo {
    pub(crate) url: String,
    pub(crate) sha512_hex: String,
    pub(crate) version: String,
}

#[tracing::instrument(level = "trace", skip_all)]
fn mozilla_gmp_targets() -> Option<(&'static str, &'static str)> {
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some(("Linux_x86_64-gcc3", "Linux"))
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        Some(("WINNT_x86_64-msvc-x64", "WINNT"))
    } else if cfg!(all(target_os = "windows", target_arch = "aarch64")) {
        Some(("WINNT_aarch64-msvc-aarch64", "WINNT"))
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        Some(("Darwin_x86_64-gcc3", "Darwin"))
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some(("Darwin_aarch64-gcc3", "Darwin"))
    } else {
        None
    }
}

/// Parses Mozilla's GMP XML manifest for Google's official Widevine `.crx3` URL
/// and SHA-512 hash.
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn parse_gmp_update_xml(xml: &str) -> Result<GmpPackageInfo, WidevineError> {
    let doc = Document::parse(xml)
        .map_err(|err| WidevineError::DownloadFailed(format!("Invalid GMP update XML: {err}")))?;
    let node = doc
        .descendants()
        .find(|el| {
            el.has_tag_name("addon")
                && el.attribute("id").is_some_and(|id| id.contains("widevine"))
                && el.attribute("URL").is_some()
        })
        .or_else(|| {
            doc.descendants()
                .find(|el| el.has_tag_name("patch") && el.attribute("URL").is_some())
        })
        .ok_or_else(|| {
            WidevineError::DownloadFailed("GMP update XML missing Widevine package URL".to_string())
        })?;
    let url = node
        .attribute("URL")
        .ok_or_else(|| WidevineError::DownloadFailed("Missing Widevine URL".to_string()))?
        .to_string();
    let sha512_hex = node
        .attribute("hashValue")
        .ok_or_else(|| WidevineError::DownloadFailed("Missing Widevine hashValue".to_string()))?
        .to_ascii_lowercase();
    let version = node.attribute("version").unwrap_or("unknown").to_string();
    Ok(GmpPackageInfo {
        url,
        sha512_hex,
        version,
    })
}

/// Verifies `data`'s SHA-512 hex digest against `expected_hex`.
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn verify_sha512(data: &[u8], expected_hex: &str) -> Result<(), WidevineError> {
    let digest = Sha512::digest(data);
    let actual_hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    if actual_hex != expected_hex.trim().to_ascii_lowercase() {
        return Err(WidevineError::IntegrityMismatch(format!(
            "SHA-512 mismatch (expected {}, got {})",
            expected_hex.trim(),
            actual_hex
        )));
    }
    Ok(())
}

/// Strips the CRX3 binary header (`Cr24` + version + header length) and returns
/// the inner ZIP slice.
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn strip_crx3_header(crx: &[u8]) -> Result<&[u8], WidevineError> {
    if crx.len() < 12 || &crx[0..4] != CRX3_MAGIC {
        return Err(WidevineError::DownloadFailed(
            "Invalid CRX3 magic header".to_string(),
        ));
    }
    let version = u32::from_le_bytes([crx[4], crx[5], crx[6], crx[7]]);
    if version != CRX3_VERSION {
        return Err(WidevineError::DownloadFailed(format!(
            "Unsupported CRX version: {version}"
        )));
    }
    let header_len = u32::from_le_bytes([crx[8], crx[9], crx[10], crx[11]]) as usize;
    let zip_start = 12usize
        .checked_add(header_len)
        .filter(|&end| end < crx.len())
        .ok_or_else(|| WidevineError::DownloadFailed("Truncated CRX3 header".to_string()))?;
    Ok(&crx[zip_start..])
}

#[tracing::instrument(level = "debug", skip_all)]
fn write_file_atomic(target: &Path, bytes: &[u8], executable: bool) -> Result<(), WidevineError> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| WidevineError::DownloadFailed(format!("mkdir failed: {err}")))?;
    }
    let tmp_path = target.with_extension("tmp");
    // instrument: ignore
    fs::write(&tmp_path, bytes)
        .map_err(|err| WidevineError::DownloadFailed(format!("write failed: {err}")))?;
    #[cfg(unix)]
    if executable {
        fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o755))
            .map_err(|err| WidevineError::DownloadFailed(format!("chmod failed: {err}")))?;
    }
    #[cfg(not(unix))]
    let _ = executable;
    fs::rename(&tmp_path, target)
        .map_err(|err| WidevineError::DownloadFailed(format!("rename failed: {err}")))?;
    Ok(())
}

#[tracing::instrument(level = "debug", skip_all)]
fn extract_cdm_binary(
    reader: &mut impl Read,
    dest_dir: &Path,
    target_name: &str,
    label: &str,
) -> Result<PathBuf, WidevineError> {
    let mut buf = Vec::new();
    reader
        .read_to_end(&mut buf)
        .map_err(|err| WidevineError::DownloadFailed(format!("{label} read error: {err}")))?;
    let out_path = dest_dir.join(target_name);
    write_file_atomic(&out_path, &buf, true)?;
    Ok(out_path)
}

#[tracing::instrument(level = "debug", skip_all)]
fn try_extract_manifest(reader: &mut impl Read, dest_dir: &Path) {
    let mut buf = Vec::new();
    if let Err(err) = reader.read_to_end(&mut buf) {
        warn!("Failed to read Widevine manifest.json from archive: {err}");
        return;
    }
    if let Err(err) = write_file_atomic(&dest_dir.join("manifest.json"), &buf, false) {
        warn!("Failed to write Widevine manifest.json: {err}");
    }
}

/// Extracts the CDM binary and optional `manifest.json` from a ZIP payload into
/// `dest_dir`.
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn extract_cdm_from_zip(
    zip_bytes: &[u8],
    dest_dir: &Path,
) -> Result<PathBuf, WidevineError> {
    let target_name = cdm_filename();
    let mut archive = ZipArchive::new(Cursor::new(zip_bytes))
        .map_err(|err| WidevineError::DownloadFailed(format!("Invalid CDM zip: {err}")))?;
    let mut extracted_lib: Option<PathBuf> = None;

    for idx in 0..archive.len() {
        let mut entry = archive
            .by_index(idx)
            .map_err(|err| WidevineError::DownloadFailed(format!("Zip entry error: {err}")))?;
        let name = entry.name().to_string();
        if name.ends_with(target_name) {
            extracted_lib = Some(extract_cdm_binary(
                &mut entry,
                dest_dir,
                target_name,
                "Zip",
            )?);
        } else if name.ends_with("manifest.json") && !name.contains("..") {
            try_extract_manifest(&mut entry, dest_dir);
        }
    }

    extracted_lib.ok_or_else(|| {
        WidevineError::DownloadFailed(format!("CDM archive did not contain {target_name}"))
    })
}

#[tracing::instrument(level = "debug", skip_all)]
fn extract_data_tar_xz(deb_bytes: &[u8]) -> Result<Vec<u8>, WidevineError> {
    let mut ar_archive = ArArchive::new(Cursor::new(deb_bytes));
    while let Some(entry_res) = ar_archive.next_entry() {
        let mut entry = entry_res
            .map_err(|err| WidevineError::DownloadFailed(format!("Invalid deb archive: {err}")))?;
        let name = String::from_utf8_lossy(entry.header().identifier());
        if name.starts_with("data.tar.xz") {
            let mut buf = Vec::new();
            entry
                .read_to_end(&mut buf)
                .map_err(|err| WidevineError::DownloadFailed(format!("deb read error: {err}")))?;
            return Ok(buf);
        }
    }
    Err(WidevineError::DownloadFailed(
        "deb archive missing data.tar.xz".to_string(),
    ))
}

/// Extracts `libwidevinecdm.so` and `manifest.json` from Google's official
/// Chrome ARM64 `.deb`.
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn extract_cdm_from_deb(
    deb_bytes: &[u8],
    dest_dir: &Path,
) -> Result<PathBuf, WidevineError> {
    let target_name = cdm_filename();
    let xz_bytes = extract_data_tar_xz(deb_bytes)?;
    let xz_reader = XzReader::new(Cursor::new(xz_bytes), false);
    let mut tar_archive = TarArchive::new(xz_reader);
    let mut extracted_lib: Option<PathBuf> = None;

    let entries = tar_archive
        .entries()
        .map_err(|err| WidevineError::DownloadFailed(format!("Invalid tar.xz stream: {err}")))?;
    for entry_res in entries {
        let mut entry = entry_res
            .map_err(|err| WidevineError::DownloadFailed(format!("tar entry error: {err}")))?;
        let path_str = entry
            .path()
            .map_err(|err| WidevineError::DownloadFailed(format!("tar path error: {err}")))?
            .to_string_lossy()
            .to_string();
        if path_str.contains("WidevineCdm") && path_str.ends_with(target_name) {
            extracted_lib = Some(extract_cdm_binary(
                &mut entry,
                dest_dir,
                target_name,
                "tar",
            )?);
        } else if path_str.contains("WidevineCdm") && path_str.ends_with("manifest.json") {
            try_extract_manifest(&mut entry, dest_dir);
        }
    }

    extracted_lib.ok_or_else(|| {
        WidevineError::DownloadFailed(format!("Chrome ARM64 deb missing Widevine {target_name}"))
    })
}

#[tracing::instrument(level = "debug", skip_all)]
async fn fetch_bytes(client: &Client, url: &str, label: &str) -> Result<Vec<u8>, WidevineError> {
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|err| WidevineError::DownloadFailed(format!("{label} fetch failed: {err}")))?
        .error_for_status()
        .map_err(|err| WidevineError::DownloadFailed(format!("{label} HTTP error: {err}")))?;
    let bytes = response
        .bytes()
        .await
        .map_err(|err| WidevineError::DownloadFailed(format!("{label} read failed: {err}")))?;
    Ok(bytes.to_vec())
}

#[tracing::instrument(level = "debug", skip_all)]
async fn download_gmp_cdm(
    client: &Client,
    dest_dir: &Path,
    build_target: &str,
    os_name: &str,
) -> Result<PathBuf, WidevineError> {
    let update_url = format!(
        "https://aus5.mozilla.org/update/3/GMP/138.0/20250501000000/{build_target}/en-US/release/{os_name}/default/default/update.xml"
    );
    let xml_bytes = fetch_bytes(client, &update_url, "GMP manifest").await?;
    let xml = String::from_utf8(xml_bytes)
        .map_err(|err| WidevineError::DownloadFailed(format!("GMP manifest UTF-8 error: {err}")))?;
    let pkg = parse_gmp_update_xml(&xml)?;
    let crx_bytes = fetch_bytes(client, &pkg.url, "CRX3").await?;
    verify_sha512(&crx_bytes, &pkg.sha512_hex)?;
    let zip_owned = strip_crx3_header(&crx_bytes)?.to_vec();
    let dest = dest_dir.to_path_buf();
    tokio::task::spawn_blocking(move || extract_cdm_from_zip(&zip_owned, &dest))
        .await
        .map_err(|err| WidevineError::DownloadFailed(format!("Extract task failed: {err}")))?
}

#[tracing::instrument(level = "debug", skip_all)]
async fn download_arm64_deb_cdm(
    client: &Client,
    dest_dir: &Path,
) -> Result<PathBuf, WidevineError> {
    let deb_bytes = fetch_bytes(client, CHROME_ARM64_DEB_URL, "Chrome ARM64 deb").await?;
    let dest = dest_dir.to_path_buf();
    tokio::task::spawn_blocking(move || extract_cdm_from_deb(&deb_bytes, &dest))
        .await
        .map_err(|err| WidevineError::DownloadFailed(format!("Extract task failed: {err}")))?
}

/// Downloads and verifies the official Widevine CDM package into `dest_dir`.
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) async fn download_official_cdm(
    client: &Client,
    dest_dir: &Path,
) -> Result<PathBuf, WidevineError> {
    if let Some((build_target, os_name)) = mozilla_gmp_targets() {
        return download_gmp_cdm(client, dest_dir, build_target, os_name).await;
    }
    if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        return download_arm64_deb_cdm(client, dest_dir).await;
    }
    Err(WidevineError::UnsupportedPlatform)
}
