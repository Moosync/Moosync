use std::io::{Cursor, Write};

use sha2::{Digest, Sha512};
use tempdir::TempDir;
use zip::{ZipWriter, write::SimpleFileOptions};

use super::{
    CdmSource,
    locator::{
        cdm_filename, extract_cdm_from_zip, locate_cdm, parse_gmp_update_xml, strip_crx3_header,
        verify_sha512,
    },
};

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_parse_gmp_update_xml_extracts_fields() {
    let xml = r#"<?xml version="1.0"?>
<updates>
  <addons>
    <addon id="gmp-widevinecdm">
      <patch URL="https://edgedl.me.gvt1.com/test.crx3" hashFunction="sha512" hashValue="ABCD1234" version="4.10.3050.0"/>
    </addon>
  </addons>
</updates>"#;

    let parsed = parse_gmp_update_xml(xml).unwrap();

    assert_eq!(parsed.url, "https://edgedl.me.gvt1.com/test.crx3");
    assert_eq!(parsed.sha512_hex, "abcd1234");
    assert_eq!(parsed.version, "4.10.3050.0");
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_verify_sha512_matches_and_rejects_mismatch() {
    let data = b"official-widevine-bytes";
    let expected: String = Sha512::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();

    let ok_res = verify_sha512(data, &expected);
    let err_res = verify_sha512(data, "0000");

    assert!(ok_res.is_ok());
    assert!(err_res.is_err());
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_strip_crx3_header_returns_zip_payload() {
    let mut crx = Vec::new();
    crx.extend_from_slice(b"Cr24");
    crx.extend_from_slice(&3u32.to_le_bytes());
    crx.extend_from_slice(&4u32.to_le_bytes());
    crx.extend_from_slice(&[0xAA, 0xBB, 0xCC, 0xDD]);
    crx.extend_from_slice(b"PK\x03\x04payload");

    let zip = strip_crx3_header(&crx).unwrap();

    assert_eq!(zip, b"PK\x03\x04payload");
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_extract_cdm_from_zip_writes_library_and_manifest() {
    let tmp = TempDir::new("wv_zip_extract").unwrap();
    let filename = cdm_filename();
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut cursor);
        writer
            .start_file(
                format!("_platform_specific/linux_x64/{filename}"),
                SimpleFileOptions::default(),
            )
            .unwrap();
        writer.write_all(b"cdm-binary").unwrap();
        writer
            .start_file("manifest.json", SimpleFileOptions::default())
            .unwrap();
        writer.write_all(br#"{"version":"4.10.3050.0"}"#).unwrap();
        writer.finish().unwrap();
    }

    let extracted = extract_cdm_from_zip(cursor.get_ref(), tmp.path()).unwrap();

    assert_eq!(extracted, tmp.path().join(filename));
    assert_eq!(std::fs::read(&extracted).unwrap(), b"cdm-binary");
    assert!(tmp.path().join("manifest.json").exists());
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_locate_cdm_prefers_custom_override() {
    let tmp = TempDir::new("wv_locate_custom").unwrap();
    let custom_file = tmp.path().join(cdm_filename());
    std::fs::write(&custom_file, b"custom").unwrap();
    std::fs::write(
        tmp.path().join("manifest.json"),
        br#"{"version":"4.10.9999.0"}"#,
    )
    .unwrap();

    let located = locate_cdm(tmp.path(), Some(&custom_file)).unwrap();

    assert_eq!(located.source, CdmSource::Custom);
    assert_eq!(located.path, custom_file);
    assert_eq!(located.version.as_deref(), Some("4.10.9999.0"));
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_parse_gmp_update_xml_extracts_mozilla_addon_element() {
    let xml = r#"<?xml version="1.0"?>
<updates>
    <addons>
        <addon id="gmp-gmpopenh264" URL="https://example.com/openh264.zip" hashFunction="sha512" hashValue="1111" version="2.7.0"/>
        <addon id="gmp-widevinecdm" URL="https://edgedl.me.gvt1.com/widevine.crx3" hashFunction="sha512" hashValue="DEADbeef" version="4.10.3050.0"/>
    </addons>
</updates>"#;

    let parsed = parse_gmp_update_xml(xml).unwrap();

    assert_eq!(parsed.url, "https://edgedl.me.gvt1.com/widevine.crx3");
    assert_eq!(parsed.sha512_hex, "deadbeef");
    assert_eq!(parsed.version, "4.10.3050.0");
}

#[cfg(target_os = "linux")]
#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_add_linux_flatpak_roots_discovers_browsers() {
    let tmp = TempDir::new("wv_flatpak_roots").unwrap();
    let floorp_lib = tmp.path().join(
        ".var/app/one.ablaze.floorp/.floorp/default/gmp-widevinecdm/4.10.3112.0/libwidevinecdm.so",
    );
    std::fs::create_dir_all(floorp_lib.parent().unwrap()).unwrap();
    std::fs::write(&floorp_lib, b"floorp-cdm").unwrap();
    let chrome_lib = tmp
        .path()
        .join(".local/share/flatpak/app/com.google.Chrome/current/active/files/extra/WidevineCdm/_platform_specific/linux_x64/libwidevinecdm.so");
    std::fs::create_dir_all(chrome_lib.parent().unwrap()).unwrap();
    std::fs::write(&chrome_lib, b"chrome-cdm").unwrap();

    let mut roots = Vec::new();
    super::locator::add_linux_flatpak_roots(tmp.path(), &mut roots);
    let mut found = Vec::new();
    for root in roots {
        super::locator::collect_cdm_candidates_in_dir(&root, cdm_filename(), &mut found);
    }

    assert!(found.iter().any(|(path, version)| {
        path == &floorp_lib && version.as_deref() == Some("4.10.3112.0")
    }));
    assert!(found.iter().any(|(path, _)| path == &chrome_lib));
}
