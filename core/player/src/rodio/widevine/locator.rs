use std::{
    env, fs,
    path::{Path, PathBuf},
};

use serde_json::Value;

use super::CdmSource;
#[cfg(test)]
pub(crate) use super::download::{
    extract_cdm_from_zip, parse_gmp_update_xml, strip_crx3_header, verify_sha512,
};

const CDM_ENV_VAR: &str = "MOOSYNC_WIDEVINE_CDM_PATH";

/// Metadata for a discovered desktop Widevine CDM shared library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LocatedCdm {
    pub(crate) path: PathBuf,
    pub(crate) source: CdmSource,
    pub(crate) version: Option<String>,
}

/// Platform-specific Widevine CDM library filename.
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn cdm_filename() -> &'static str {
    if cfg!(target_os = "windows") {
        "widevinecdm.dll"
    } else if cfg!(target_os = "macos") {
        "libwidevinecdm.dylib"
    } else {
        "libwidevinecdm.so"
    }
}

#[tracing::instrument(level = "trace", skip_all)]
fn platform_subdir() -> &'static str {
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        "linux_x64"
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        "linux_arm64"
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        "mac_x64"
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        "mac_arm64"
    } else if cfg!(all(target_os = "windows", target_arch = "aarch64")) {
        "win_arm64"
    } else {
        "win_x64"
    }
}

#[tracing::instrument(level = "trace", skip_all)]
fn parse_version_tuple(raw: &str) -> Vec<u64> {
    raw.split('.')
        .filter_map(|part| part.trim().parse::<u64>().ok())
        .collect()
}

#[tracing::instrument(level = "trace", skip_all)]
fn read_manifest_version(dir: &Path) -> Option<String> {
    let manifest_path = dir.join("manifest.json");
    let raw = fs::read_to_string(&manifest_path).ok()?;
    let json: Value = serde_json::from_str(&raw).ok()?;
    json.get("version")
        .and_then(Value::as_str)
        .map(str::to_string)
}

#[tracing::instrument(level = "trace", skip_all)]
fn push_dir_candidates(
    dir: &Path,
    filename: &str,
    fallback_version: Option<String>,
    out: &mut Vec<(PathBuf, Option<String>)>,
) {
    let direct = dir.join(filename);
    if direct.is_file() {
        let version = read_manifest_version(dir).or_else(|| fallback_version.clone());
        out.push((direct, version));
    }
    let plat_dir = dir.join("_platform_specific").join(platform_subdir());
    let plat_lib = plat_dir.join(filename);
    if plat_lib.is_file() {
        let version = read_manifest_version(dir)
            .or_else(|| read_manifest_version(&plat_dir))
            .or(fallback_version);
        out.push((plat_lib, version));
    }
}

/// Scans `dir` and its immediate subdirectories for CDM library binaries and
/// their versions.
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn collect_cdm_candidates_in_dir(
    dir: &Path,
    filename: &str,
    out: &mut Vec<(PathBuf, Option<String>)>,
) {
    push_dir_candidates(dir, filename, None, out);
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let sub = entry.path();
        if sub.is_dir() {
            let dir_name = sub.file_name().and_then(|n| n.to_str()).map(str::to_string);
            push_dir_candidates(&sub, filename, dir_name, out);
        }
    }
}

#[tracing::instrument(level = "trace", skip_all)]
fn add_gecko_profile_roots(profiles_dir: &Path, roots: &mut Vec<PathBuf>) {
    let Ok(profiles) = fs::read_dir(profiles_dir) else {
        return;
    };
    for entry in profiles.flatten() {
        let gmp = entry.path().join("gmp-widevinecdm");
        if gmp.is_dir() {
            roots.push(gmp);
        }
    }
}

/// Appends Linux Flatpak browser data and installation paths that may hold
/// Widevine CDMs.
#[cfg(target_os = "linux")]
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn add_linux_flatpak_roots(home: &Path, roots: &mut Vec<PathBuf>) {
    let var_app = home.join(".var/app");
    for rel in [
        "com.google.Chrome/config/google-chrome/WidevineCdm",
        "org.chromium.Chromium/config/chromium/WidevineCdm",
        "com.brave.Browser/config/BraveSoftware/Brave-Browser/WidevineCdm",
        "com.microsoft.Edge/config/microsoft-edge/WidevineCdm",
        "com.vivaldi.Vivaldi/config/vivaldi/WidevineCdm",
        "com.opera.Opera/config/opera/WidevineCdm",
        "io.github.ungoogled_software.ungoogled_chromium/config/chromium/WidevineCdm",
    ] {
        roots.push(var_app.join(rel));
    }
    for rel in [
        "org.mozilla.firefox/.mozilla/firefox",
        "one.ablaze.floorp/.floorp",
        "app.zen_browser.zen/.zen",
        "io.gitlab.librewolf-community/.librewolf",
        "net.waterfox.waterfox/.waterfox",
    ] {
        add_gecko_profile_roots(&var_app.join(rel), roots);
    }

    let app_roots = [
        home.join(".local/share/flatpak/app"),
        PathBuf::from("/var/lib/flatpak/app"),
    ];
    for app_root in &app_roots {
        for app_id in [
            "com.google.Chrome",
            "org.chromium.Chromium",
            "com.brave.Browser",
            "com.microsoft.Edge",
            "com.vivaldi.Vivaldi",
            "com.opera.Opera",
        ] {
            let files = app_root.join(app_id).join("current/active/files");
            roots.push(files.join("extra/WidevineCdm"));
            roots.push(files.join("WidevineCdm"));
            roots.push(files.join("chromium/WidevineCdm"));
        }
    }
}

#[cfg(target_os = "linux")]
#[tracing::instrument(level = "debug", skip_all)]
fn browser_search_roots() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = [
        "/opt/google/chrome/WidevineCdm",
        "/opt/microsoft/msedge/WidevineCdm",
        "/opt/brave.com/brave/WidevineCdm",
        "/opt/vivaldi/WidevineCdm",
        "/usr/lib/chromium",
        "/usr/lib/chromium/WidevineCdm",
        "/usr/lib64/chromium-browser/WidevineCdm",
    ]
    .into_iter()
    .map(PathBuf::from)
    .collect();

    if let Ok(home) = env::var("HOME") {
        let home = PathBuf::from(home);
        for rel in [
            ".config/google-chrome/WidevineCdm",
            ".config/chromium/WidevineCdm",
            ".config/BraveSoftware/Brave-Browser/WidevineCdm",
            ".config/microsoft-edge/WidevineCdm",
            ".config/vivaldi/WidevineCdm",
        ] {
            roots.push(home.join(rel));
        }
        for rel in [
            ".mozilla/firefox",
            ".floorp",
            ".zen",
            ".librewolf",
            ".waterfox",
        ] {
            add_gecko_profile_roots(&home.join(rel), &mut roots);
        }
        add_linux_flatpak_roots(&home, &mut roots);
    }
    roots
}

#[cfg(target_os = "macos")]
#[tracing::instrument(level = "debug", skip_all)]
fn browser_search_roots() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = [
        "/Applications/Google Chrome.app/Contents/Frameworks/Google Chrome Framework.framework/Libraries/WidevineCdm",
        "/Applications/Microsoft Edge.app/Contents/Frameworks/Microsoft Edge Framework.framework/Libraries/WidevineCdm",
        "/Applications/Brave Browser.app/Contents/Frameworks/Brave Browser Framework.framework/Libraries/WidevineCdm",
    ]
    .into_iter()
    .map(PathBuf::from)
    .collect();

    if let Ok(home) = env::var("HOME") {
        let support = PathBuf::from(home).join("Library/Application Support");
        for rel in [
            "Google/Chrome/WidevineCdm",
            "Chromium/WidevineCdm",
            "BraveSoftware/Brave-Browser/WidevineCdm",
            "Microsoft Edge/WidevineCdm",
        ] {
            roots.push(support.join(rel));
        }
        add_gecko_profile_roots(&support.join("Firefox/Profiles"), &mut roots);
    }
    roots
}

#[cfg(target_os = "windows")]
#[tracing::instrument(level = "debug", skip_all)]
fn browser_search_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(local_app_data) = env::var("LOCALAPPDATA") {
        let base = PathBuf::from(local_app_data);
        for rel in [
            r"Google\Chrome\User Data\WidevineCdm",
            r"Chromium\User Data\WidevineCdm",
            r"BraveSoftware\Brave-Browser\User Data\WidevineCdm",
            r"Microsoft\Edge\User Data\WidevineCdm",
        ] {
            roots.push(base.join(rel));
        }
    }
    if let Ok(program_files) = env::var("ProgramFiles") {
        let base = PathBuf::from(program_files);
        roots.push(base.join(r"Google\Chrome\Application"));
        roots.push(base.join(r"Microsoft\Edge\Application"));
    }
    if let Ok(appdata) = env::var("APPDATA") {
        add_gecko_profile_roots(
            &PathBuf::from(appdata).join(r"Mozilla\Firefox\Profiles"),
            &mut roots,
        );
    }
    roots
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
#[tracing::instrument(level = "debug", skip_all)]
fn browser_search_roots() -> Vec<PathBuf> { Vec::new() }

#[tracing::instrument(level = "trace", skip_all)]
fn custom_cdm_from_path(path: PathBuf) -> Option<LocatedCdm> {
    if !path.is_file() {
        return None;
    }
    let version = path.parent().and_then(read_manifest_version);
    Some(LocatedCdm {
        path,
        source: CdmSource::Custom,
        version,
    })
}

/// Locates the highest-version available desktop Widevine CDM library.
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn locate_cdm(cdm_dir: &Path, custom_path: Option<&Path>) -> Option<LocatedCdm> {
    if let Some(found) = custom_path.and_then(|p| custom_cdm_from_path(p.to_path_buf())) {
        return Some(found);
    }
    if let Ok(env_path) = env::var(CDM_ENV_VAR)
        && let Some(found) = custom_cdm_from_path(PathBuf::from(env_path))
    {
        return Some(found);
    }

    let filename = cdm_filename();
    let mut system_candidates = Vec::new();
    for root in browser_search_roots() {
        collect_cdm_candidates_in_dir(&root, filename, &mut system_candidates);
    }
    if let Some((path, version)) = system_candidates.into_iter().max_by(|(_, a), (_, b)| {
        parse_version_tuple(a.as_deref().unwrap_or(""))
            .cmp(&parse_version_tuple(b.as_deref().unwrap_or("")))
    }) {
        return Some(LocatedCdm {
            path,
            source: CdmSource::SystemBrowser,
            version,
        });
    }

    let mut downloaded = Vec::new();
    collect_cdm_candidates_in_dir(cdm_dir, filename, &mut downloaded);
    downloaded
        .into_iter()
        .next()
        .map(|(path, version)| LocatedCdm {
            path,
            source: CdmSource::Downloaded,
            version,
        })
}
