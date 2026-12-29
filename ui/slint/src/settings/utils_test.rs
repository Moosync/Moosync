use std::{
    fs,
    time::{SystemTime, UNIX_EPOCH},
};

use preferences_proto::moosync::types::{
    PreferenceItem as ProtoPreferenceItem, PreferenceOption as ProtoPreferenceOption,
    PreferenceType as ProtoPreferenceType, PreferenceValue, StatusDot as ProtoStatusDot,
    StatusDotColor as ProtoStatusDotColor, StatusDotList, StringList, preference_value,
};
use slint::Model;
use tracing_test::traced_test;

use crate::{
    PreferenceItem, PreferenceOption, PreferenceType, StatusDotColor, StatusDotItem,
    settings::{sanitize_pref_file_name, sync_extension_pref_file},
};

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_preference_option_from_proto() {
    let proto_opt = ProtoPreferenceOption {
        id: "test_opt".to_string(),
        label: "Test Label".to_string(),
    };

    let opt: PreferenceOption = proto_opt.into();

    assert_eq!(opt.id, "test_opt");
    assert_eq!(opt.label, "Test Label");
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_preference_item_from_proto() {
    let proto_data = ProtoPreferenceItem {
        id: "test_key".to_string(),
        pref_type: ProtoPreferenceType::ToggleGroup as i32,
        title: "Test Title".to_string(),
        subtitle: "Test Subtitle".to_string(),
        placeholder: Some("placeholder".to_string()),
        validation: "validation".to_string(),
        options: vec![ProtoPreferenceOption {
            id: "opt1".to_string(),
            label: "Opt 1".to_string(),
        }],
        value: Some(PreferenceValue {
            value: Some(preference_value::Value::BoolValue(true)),
        }),
        default: None,
    };

    let item: PreferenceItem = proto_data.into();

    assert_eq!(item.id, "test_key");
    assert_eq!(item.pref_type, PreferenceType::ToggleGroup);
    assert_eq!(item.title, "Test Title");
    assert_eq!(item.subtitle, "Test Subtitle");
    assert_eq!(item.placeholder, "placeholder");
    assert_eq!(item.validation, "validation");
    assert!(item.value_bool);
    assert_eq!(item.options.row_count(), 1);
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_preference_item_roundtrip() {
    let proto_item = ProtoPreferenceItem {
        id: "paths".to_string(),
        pref_type: ProtoPreferenceType::PathSelector as i32,
        title: "Paths".to_string(),
        subtitle: "Sub".to_string(),
        placeholder: Some("ph".to_string()),
        validation: "val".to_string(),
        options: vec![],
        value: Some(PreferenceValue {
            value: Some(preference_value::Value::ListValue(StringList {
                values: vec!["/music".to_string()],
            })),
        }),
        default: None,
    };

    let ui_item: PreferenceItem = proto_item.clone().into();
    assert_eq!(ui_item.value_list.row_count(), 1);
    assert_eq!(ui_item.value_list.row_data(0).unwrap(), "/music");

    let converted_back: ProtoPreferenceItem = ui_item.into();
    assert_eq!(converted_back.id, proto_item.id);
    assert_eq!(converted_back.pref_type, proto_item.pref_type);
    assert_eq!(converted_back.value, proto_item.value);
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_preference_item_number_and_text_roundtrip() {
    let number_item = ProtoPreferenceItem {
        id: "num".to_string(),
        pref_type: ProtoPreferenceType::NumberInputGroup as i32,
        title: "Number".to_string(),
        subtitle: "".to_string(),
        placeholder: None,
        validation: "".to_string(),
        options: vec![],
        value: Some(PreferenceValue {
            value: Some(preference_value::Value::NumberValue(42.5)),
        }),
        default: None,
    };
    let ui_num: PreferenceItem = number_item.clone().into();
    assert_eq!(ui_num.value_number, 42.5);
    let back_num: ProtoPreferenceItem = ui_num.into();
    assert_eq!(back_num.value, number_item.value);

    let text_item = ProtoPreferenceItem {
        id: "txt".to_string(),
        pref_type: ProtoPreferenceType::TextInputGroup as i32,
        title: "Text".to_string(),
        subtitle: "".to_string(),
        placeholder: None,
        validation: "".to_string(),
        options: vec![],
        value: None,
        default: Some(PreferenceValue {
            value: Some(preference_value::Value::StringValue(
                "default_str".to_string(),
            )),
        }),
    };
    let ui_txt: PreferenceItem = text_item.into();
    assert_eq!(ui_txt.value_string.as_str(), "default_str");
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_preference_type_all_variants_roundtrip() {
    let variants = [
        (
            ProtoPreferenceType::PathSelector,
            PreferenceType::PathSelector,
        ),
        (
            ProtoPreferenceType::SingleFileInput,
            PreferenceType::SingleFileInput,
        ),
        (
            ProtoPreferenceType::NumberInputGroup,
            PreferenceType::NumberInputGroup,
        ),
        (
            ProtoPreferenceType::TextInputGroup,
            PreferenceType::TextInputGroup,
        ),
        (
            ProtoPreferenceType::ToggleGroup,
            PreferenceType::ToggleGroup,
        ),
        (ProtoPreferenceType::RadioGroup, PreferenceType::RadioGroup),
        (
            ProtoPreferenceType::DropdownGroup,
            PreferenceType::DropdownGroup,
        ),
        (
            ProtoPreferenceType::TextArrayInput,
            PreferenceType::TextArrayInput,
        ),
        (
            ProtoPreferenceType::StatusGroup,
            PreferenceType::StatusGroup,
        ),
        (
            ProtoPreferenceType::ButtonGroup,
            PreferenceType::ButtonGroup,
        ),
        (
            ProtoPreferenceType::ActionGroup,
            PreferenceType::ActionGroup,
        ),
    ];

    for (proto_type, slint_type) in variants {
        let converted: PreferenceType = proto_type.into();
        assert_eq!(converted, slint_type);
        let back: ProtoPreferenceType = converted.into();
        assert_eq!(back, proto_type);
    }

    let unspecified = ProtoPreferenceType::Unspecified;
    let converted: PreferenceType = unspecified.into();
    assert_eq!(converted, PreferenceType::TextInputGroup);
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_preference_option_roundtrip() {
    let proto_opt = ProtoPreferenceOption {
        id: "opt_id".to_string(),
        label: "Opt Label".to_string(),
    };
    let opt: PreferenceOption = proto_opt.clone().into();
    let back: ProtoPreferenceOption = opt.into();
    assert_eq!(back.id, proto_opt.id);
    assert_eq!(back.label, proto_opt.label);
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_preference_item_status_group_roundtrip() {
    let proto_dots = vec![
        ProtoStatusDot {
            title: "ReShade".to_string(),
            subtitle: "6.8.0 (Add-on Edition)".to_string(),
            color: ProtoStatusDotColor::Info as i32,
        },
        ProtoStatusDot {
            title: "vkBasalt".to_string(),
            subtitle: "0.3.2.10-1".to_string(),
            color: ProtoStatusDotColor::Warn as i32,
        },
        ProtoStatusDot {
            title: "MangoHud".to_string(),
            subtitle: "Error".to_string(),
            color: ProtoStatusDotColor::Error as i32,
        },
        ProtoStatusDot {
            title: "Gamescope".to_string(),
            subtitle: "Disabled".to_string(),
            color: ProtoStatusDotColor::Off as i32,
        },
    ];
    let proto_item = ProtoPreferenceItem {
        id: "ext_status".to_string(),
        pref_type: ProtoPreferenceType::StatusGroup as i32,
        title: "Status".to_string(),
        subtitle: "Component status".to_string(),
        placeholder: None,
        validation: String::new(),
        options: vec![],
        value: Some(PreferenceValue {
            value: Some(preference_value::Value::StatusList(StatusDotList {
                values: proto_dots,
            })),
        }),
        default: None,
    };

    let ui_item: PreferenceItem = proto_item.clone().into();
    assert_eq!(ui_item.pref_type, PreferenceType::StatusGroup);
    assert_eq!(ui_item.status_dots.row_count(), 4);
    let first: StatusDotItem = ui_item.status_dots.row_data(0).unwrap();
    assert_eq!(first.title, "ReShade");
    assert_eq!(first.subtitle, "6.8.0 (Add-on Edition)");
    assert_eq!(first.color, StatusDotColor::Info);
    assert_eq!(
        ui_item.status_dots.row_data(1).unwrap().color,
        StatusDotColor::Warn
    );
    assert_eq!(
        ui_item.status_dots.row_data(2).unwrap().color,
        StatusDotColor::Error
    );
    assert_eq!(
        ui_item.status_dots.row_data(3).unwrap().color,
        StatusDotColor::Off
    );

    let converted_back: ProtoPreferenceItem = ui_item.into();
    assert_eq!(converted_back.id, proto_item.id);
    assert_eq!(converted_back.pref_type, proto_item.pref_type);
    assert_eq!(converted_back.value, proto_item.value);
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_default_value_used_as_placeholder_when_empty() {
    let item_no_placeholder = ProtoPreferenceItem {
        id: "default_ph".to_string(),
        pref_type: ProtoPreferenceType::TextInputGroup as i32,
        title: "Host".to_string(),
        subtitle: "".to_string(),
        placeholder: None,
        validation: "".to_string(),
        options: vec![],
        value: None,
        default: Some(PreferenceValue {
            value: Some(preference_value::Value::StringValue(
                "http://localhost:8080".to_string(),
            )),
        }),
    };
    let ui_no_ph: PreferenceItem = item_no_placeholder.into();
    assert_eq!(ui_no_ph.placeholder.as_str(), "http://localhost:8080");

    let item_explicit_placeholder = ProtoPreferenceItem {
        id: "explicit_ph".to_string(),
        pref_type: ProtoPreferenceType::TextInputGroup as i32,
        title: "Host".to_string(),
        subtitle: "".to_string(),
        placeholder: Some("Enter host URL".to_string()),
        validation: "".to_string(),
        options: vec![],
        value: None,
        default: Some(PreferenceValue {
            value: Some(preference_value::Value::StringValue(
                "http://localhost:8080".to_string(),
            )),
        }),
    };
    let ui_explicit_ph: PreferenceItem = item_explicit_placeholder.into();
    assert_eq!(ui_explicit_ph.placeholder.as_str(), "Enter host URL");
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_sanitize_pref_file_name() {
    let valid_underscore = sanitize_pref_file_name("wvd_file");
    let valid_hyphen = sanitize_pref_file_name("my-file-1");
    let empty = sanitize_pref_file_name("");
    let traversal = sanitize_pref_file_name("../secret");
    let slash = sanitize_pref_file_name("dir/file");

    assert_eq!(valid_underscore.as_deref(), Some("wvd_file"));
    assert_eq!(valid_hyphen.as_deref(), Some("my-file-1"));
    assert_eq!(empty, None);
    assert_eq!(traversal, None);
    assert_eq!(slash, None);
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_sync_extension_pref_file_copy_reject_and_clear() {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base_dir = std::env::temp_dir().join(format!(
        "moosync_pref_file_test_{}_{}",
        std::process::id(),
        stamp
    ));
    let data_dir = base_dir.join("data");
    let src_dir = base_dir.join("src");
    let src_file = src_dir.join("device.wvd");
    fs::create_dir_all(&src_dir).unwrap();
    fs::write(&src_file, b"wvd-payload-bytes").unwrap();
    let dest_file = data_dir.join("pref_files").join("wvd_file");

    let copied = sync_extension_pref_file(&data_dir, "wvd_file", src_file.to_str().unwrap());
    let missing = sync_extension_pref_file(
        &data_dir,
        "wvd_file",
        base_dir.join("missing.wvd").to_str().unwrap(),
    );
    let dir_err = sync_extension_pref_file(&data_dir, "wvd_file", src_dir.to_str().unwrap());
    let bad_key = sync_extension_pref_file(&data_dir, "../bad", src_file.to_str().unwrap());
    let cleared = sync_extension_pref_file(&data_dir, "wvd_file", "");
    let cleared_again = sync_extension_pref_file(&data_dir, "wvd_file", "");
    let dest_exists_after_clear = dest_file.exists();

    assert_eq!(copied.as_deref(), Ok(src_file.to_str().unwrap()));
    assert!(missing.is_err());
    assert!(dir_err.is_err());
    assert!(bad_key.is_err());
    assert_eq!(cleared.as_deref(), Ok(""));
    assert_eq!(cleared_again.as_deref(), Ok(""));
    assert!(!dest_exists_after_clear);

    let _ = fs::remove_dir_all(&base_dir);
}
