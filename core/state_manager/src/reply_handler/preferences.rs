use extensions::ExtensionError;
use extensions_proto::struct_proto::google::protobuf::{
    Value as StructValue, value::Kind as StructValueKind,
};
use preferences::error::PreferencesError;
use preferences_proto::moosync::types::{
    PreferenceItem, PreferenceValue, preference_value::Value as PreferenceRawValue,
};
use prost::Message;
use tracing::Instrument;

use super::StateReplyHandler;

#[tracing::instrument(level = "debug", skip_all)]
fn preference_value_to_struct(raw_value: PreferenceRawValue) -> Option<StructValue> {
    let kind = match raw_value {
        PreferenceRawValue::StringValue(value) => StructValueKind::StringValue(value),
        PreferenceRawValue::BoolValue(value) => StructValueKind::BoolValue(value),
        PreferenceRawValue::NumberValue(value) => StructValueKind::NumberValue(f64::from(value)),
        _ => return None,
    };
    Some(StructValue { kind: Some(kind) })
}

#[tracing::instrument(level = "debug", skip_all)]
fn decode_stored_preference(scoped_key: &str, hex_value: &str) -> Option<StructValue> {
    let bytes = match hex::decode(hex_value) {
        Ok(decoded) => decoded,
        Err(error) => {
            tracing::debug!(
                "Failed to hex-decode stored preference '{}': {:?}",
                scoped_key,
                error
            );
            return None;
        }
    };
    match StructValue::decode(bytes.as_slice()) {
        Ok(value) => Some(value),
        Err(error) => {
            tracing::debug!(
                "Failed to decode protobuf preference '{}': {:?}",
                scoped_key,
                error
            );
            None
        }
    }
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn get_preference(
    handler: &StateReplyHandler,
    package_name: &str,
    key: &str,
) -> Result<Option<StructValue>, ExtensionError> {
    let preferences = handler.state_manager.get_preference_config();
    let scoped_key = format!("{package_name}.{key}");
    if let Some(item) = preferences.get(&scoped_key)
        && let Some(value) = item.value
        && let Some(PreferenceRawValue::StringValue(hex_value)) = value.value
        && let Some(decoded) = decode_stored_preference(&scoped_key, &hex_value)
    {
        return Ok(Some(decoded));
    }

    let raw_key = key.strip_prefix(&format!("{package_name}.")).unwrap_or(key);
    let ui_key = format!("ext:{package_name}:{raw_key}");
    if let Some(item) = preferences.get(&ui_key)
        && let Some(value) = item.value
        && let Some(raw_value) = value.value
    {
        return Ok(preference_value_to_struct(raw_value));
    }

    match handler.get_extension(package_name) {
        Ok(extension) => {
            if let Some(registered) = extension.get_ui_preference(raw_key)
                && let Some(default_value) = registered.default.or(registered.value)
                && let Some(raw_value) = default_value.value
            {
                return Ok(preference_value_to_struct(raw_value));
            }
        }
        Err(error) => {
            tracing::debug!(
                "Extension '{}' not loaded while looking up default preference '{}': {:?}",
                package_name,
                raw_key,
                error
            );
        }
    }

    Ok(None)
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn set_preference(
    handler: &StateReplyHandler,
    package_name: &str,
    key: &str,
    value: StructValue,
) -> Result<bool, ExtensionError> {
    let preferences = handler.state_manager.get_preference_config();
    let item = PreferenceItem {
        id: format!("{package_name}.{key}"),
        value: Some(PreferenceValue {
            value: Some(PreferenceRawValue::StringValue(hex::encode(
                value.encode_to_vec(),
            ))),
        }),
        ..Default::default()
    };
    preferences
        .save(item)
        .map_err(|error| ExtensionError::Sanitize(error.to_string()))?;
    Ok(true)
}

// TODO: Tie secure preferences to extension signing keys so an extension
// with a different key cannot read prior secrets.
#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn get_secure(
    handler: &StateReplyHandler,
    package_name: &str,
    key: &str,
) -> Result<Option<StructValue>, ExtensionError> {
    let preferences = handler.state_manager.get_preference_config();
    let scoped_key = format!("{package_name}.{key}");
    match preferences.get_secure::<StructValue>(scoped_key) {
        Ok(value) => Ok(Some(value)),
        Err(PreferencesError::KeyNotFound(_)) => Ok(None),
        Err(error) => Err(ExtensionError::Sanitize(error.to_string())),
    }
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn set_secure(
    handler: &StateReplyHandler,
    package_name: &str,
    key: &str,
    value: StructValue,
) -> Result<bool, ExtensionError> {
    let preferences = handler.state_manager.get_preference_config();
    let scoped_key = format!("{package_name}.{key}");
    preferences
        .set_secure(scoped_key, Some(value))
        .map_err(|error| ExtensionError::Sanitize(error.to_string()))?;
    Ok(true)
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn register_user_preference(
    handler: &StateReplyHandler,
    package_name: &str,
    items: Vec<PreferenceItem>,
) -> Result<bool, ExtensionError> {
    let extension_handler = handler.state_manager.get_extension_handler();
    let extension = extension_handler.get_extension(package_name)?;
    extension.register_ui_preferences(items);
    extension_handler.trigger_preferences_updated(package_name.to_string());
    Ok(true)
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn unregister_user_preference(
    handler: &StateReplyHandler,
    package_name: &str,
    keys: Vec<String>,
) -> Result<bool, ExtensionError> {
    let extension_handler = handler.state_manager.get_extension_handler();
    let extension = extension_handler.get_extension(package_name)?;
    extension.unregister_ui_preferences(keys);
    extension_handler.trigger_preferences_updated(package_name.to_string());
    Ok(true)
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn get_cache(
    handler: &StateReplyHandler,
    package_name: &str,
    key: &str,
) -> Result<Option<Vec<u8>>, ExtensionError> {
    let database = handler.state_manager.get_database();
    let package_owned = package_name.to_string();
    let key_owned = key.to_string();
    handler
        .runtime
        .block_on(
            async move {
                database
                    .get_extension_cache(&package_owned, &key_owned)
                    .await
            }
            .in_current_span(),
        )
        .map_err(|error| ExtensionError::Cache(error.to_string()))
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn set_cache(
    handler: &StateReplyHandler,
    package_name: &str,
    key: &str,
    data: Vec<u8>,
    ttl_seconds: Option<u64>,
) -> Result<bool, ExtensionError> {
    let database = handler.state_manager.get_database();
    let package_owned = package_name.to_string();
    let key_owned = key.to_string();
    handler
        .runtime
        .block_on(
            async move {
                database
                    .set_extension_cache(&package_owned, &key_owned, &data, ttl_seconds)
                    .await
            }
            .in_current_span(),
        )
        .map_err(|error| ExtensionError::Cache(error.to_string()))?;
    Ok(true)
}
