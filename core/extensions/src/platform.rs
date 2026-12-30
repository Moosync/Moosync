use extensions_proto::moosync::types::ExtensionBuild;

use crate::errors::ExtensionError;

pub const UNIVERSAL: &str = "universal";

const VALID_OS: &[&str] = &[
    "linux", "windows", "macos", "android", "ios", "freebsd", UNIVERSAL,
];

const VALID_ARCH: &[&str] = &["x86_64", "aarch64", "x86", "arm", UNIVERSAL];

#[tracing::instrument(level = "debug", skip_all)]
fn is_universal(value: Option<&str>) -> bool { matches!(value, None | Some("") | Some(UNIVERSAL)) }

#[tracing::instrument(level = "debug", skip_all)]
fn validate_platform_field(
    value: Option<&str>,
    valid_values: &[&str],
    package_name: &str,
) -> Result<(), ExtensionError> {
    let Some(raw) = value else {
        return Ok(());
    };
    if raw.is_empty() || valid_values.contains(&raw) {
        return Ok(());
    }
    Err(ExtensionError::InvalidPlatform {
        package_name: package_name.to_string(),
        value: raw.to_string(),
    })
}

#[tracing::instrument(level = "debug", skip_all)]
fn score_build(
    build: &ExtensionBuild,
    host_os: &str,
    host_arch: &str,
    package_name: &str,
) -> Result<Option<u8>, ExtensionError> {
    let os = build.os.as_deref();
    let arch = build.arch.as_deref();
    validate_platform_field(os, VALID_OS, package_name)?;
    validate_platform_field(arch, VALID_ARCH, package_name)?;

    let os_universal = is_universal(os);
    let arch_universal = is_universal(arch);

    let is_rosetta_fallback = host_os == "macos"
        && host_arch == "aarch64"
        && os == Some("macos")
        && arch == Some("x86_64");

    if !os_universal && os != Some(host_os) {
        return Ok(None);
    }
    if !arch_universal && arch != Some(host_arch) && !is_rosetta_fallback {
        return Ok(None);
    }

    let score = if !os_universal && !arch_universal && !is_rosetta_fallback {
        4
    } else if !os_universal && arch_universal {
        3
    } else if os_universal && !arch_universal {
        2
    } else if is_rosetta_fallback {
        1
    } else {
        0
    };
    Ok(Some(score))
}

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn select_compatible_build<'a>(
    builds: &'a [ExtensionBuild],
    host_os: &str,
    host_arch: &str,
    package_name: &str,
) -> Result<Option<&'a ExtensionBuild>, ExtensionError> {
    let mut best: Option<(u8, &'a ExtensionBuild)> = None;
    for build in builds {
        if let Some(score) = score_build(build, host_os, host_arch, package_name)? {
            let is_better = best.is_none_or(|(best_score, _)| score > best_score);
            if is_better {
                best = Some((score, build));
            }
        }
    }
    Ok(best.map(|(_, build)| build))
}
