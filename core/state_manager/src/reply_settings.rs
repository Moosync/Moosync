use extensions::ExtensionError;
use extensions_proto::moosync::types::{
    ExtensionProviderScope, GetSettingRequest, GetSettingResponse, ListSettingsRequest,
    ListSettingsResponse, ResetSettingRequest, ResetSettingResponse, SetSettingRequest,
    SetSettingResponse,
};
use preferences::keys::{
    ALL_PREFERENCES, PreferenceKeyTarget, format_extension_preference_key, is_logging_key,
    resolve_user_preference_key,
};
use preferences_proto::moosync::types::{
    PreferenceItem, PreferenceType, PreferenceValue, preference_value::Value as PreferenceRawValue,
};
use tracing::Instrument;

use crate::reply_handler::StateReplyHandler;

#[tracing::instrument(level = "debug", skip_all)]
fn validate_value_type(
    item: &PreferenceItem,
    value: &PreferenceValue,
) -> Result<(), ExtensionError> {
    let preference_type =
        PreferenceType::try_from(item.pref_type).unwrap_or(PreferenceType::Unspecified);
    let Some(raw_value) = value.value.as_ref() else {
        return Err(ExtensionError::Sanitize(format!(
            "Missing value for setting '{}'",
            item.id
        )));
    };
    let valid = match (preference_type, raw_value) {
        (PreferenceType::ToggleGroup, PreferenceRawValue::BoolValue(_)) => true,
        (PreferenceType::NumberInputGroup, PreferenceRawValue::NumberValue(number)) => {
            number.is_finite()
        }
        (
            PreferenceType::TextInputGroup | PreferenceType::SingleFileInput,
            PreferenceRawValue::StringValue(_),
        ) => true,
        (
            PreferenceType::RadioGroup | PreferenceType::DropdownGroup,
            PreferenceRawValue::StringValue(selected),
        ) => item.options.is_empty() || item.options.iter().any(|option| option.id == *selected),
        (
            PreferenceType::TextArrayInput | PreferenceType::PathSelector,
            PreferenceRawValue::ListValue(_),
        ) => true,
        _ => false,
    };
    if !valid {
        return Err(ExtensionError::Sanitize(format!(
            "Invalid value type or option for setting '{}'",
            item.id
        )));
    }
    Ok(())
}

impl StateReplyHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    fn lookup_extension_preference(
        &self,
        full_key: &str,
        target_package: &str,
        extension_key: &str,
    ) -> Option<PreferenceItem> {
        let saved = self.state_manager.get_preference_config().get(full_key);
        let schema = match self
            .state_manager
            .get_extension_handler()
            .get_extension(target_package)
        {
            Ok(extension) => extension.get_ui_preference(extension_key),
            Err(error) => {
                tracing::debug!(
                    "Extension '{}' not loaded while resolving setting '{}': {:?}",
                    target_package,
                    full_key,
                    error
                );
                None
            }
        };
        match (schema, saved) {
            (Some(mut registered), Some(stored)) => {
                registered.id = full_key.to_string();
                registered.value = stored.value.or(registered.value);
                Some(registered)
            }
            (Some(mut registered), None) => {
                registered.id = full_key.to_string();
                Some(registered)
            }
            (None, Some(stored)) => Some(stored),
            (None, None) => None,
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn notify_extension_setting(&self, target_package: &str, extension_key: &str) {
        let extension_handler = self.state_manager.get_extension_handler();
        let package_owned = target_package.to_string();
        let key_owned = extension_key.to_string();
        self.runtime.spawn(
            async move {
                extension_handler
                    .notify_preference_changed(&package_owned, &key_owned)
                    .await;
            }
            .in_current_span(),
        );
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn handle_list_settings(
        &self,
        package_name: &str,
        _request: ListSettingsRequest,
    ) -> Result<ListSettingsResponse, ExtensionError> {
        self.require_scope(package_name, ExtensionProviderScope::SettingsControls)?;
        let preferences = self.state_manager.get_preference_config();
        let mut settings: Vec<PreferenceItem> = ALL_PREFERENCES
            .iter()
            .filter(|specification| !specification.internal)
            .map(|specification| preferences.load(specification.item))
            .collect();
        for extension in self
            .state_manager
            .get_extension_handler()
            .get_active_extensions()
        {
            let extension_package = extension.get_package_name();
            for mut item in extension.get_ui_preferences() {
                let full_key = format_extension_preference_key(extension_package, &item.id);
                if let Some(stored) = preferences.get(&full_key) {
                    item.value = stored.value.or(item.value);
                }
                item.id = full_key;
                settings.push(item);
            }
        }
        Ok(ListSettingsResponse { settings })
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn handle_get_setting(
        &self,
        package_name: &str,
        request: GetSettingRequest,
    ) -> Result<GetSettingResponse, ExtensionError> {
        self.require_scope(package_name, ExtensionProviderScope::SettingsControls)?;
        let preferences = self.state_manager.get_preference_config();
        let target = resolve_user_preference_key(&request.key).map_err(ExtensionError::Sanitize)?;
        let setting = match target {
            PreferenceKeyTarget::Builtin(item) => Some(preferences.load(item)),
            PreferenceKeyTarget::Extension {
                full_key,
                package_name: target_package,
                preference_key,
            } => self.lookup_extension_preference(full_key, target_package, preference_key),
        };
        Ok(GetSettingResponse { setting })
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn handle_set_setting(
        &self,
        package_name: &str,
        request: SetSettingRequest,
    ) -> Result<SetSettingResponse, ExtensionError> {
        self.require_scope(package_name, ExtensionProviderScope::SettingsControls)?;
        let value = request
            .value
            .ok_or_else(|| ExtensionError::Sanitize("Missing setting value".to_string()))?;
        let preferences = self.state_manager.get_preference_config();
        match resolve_user_preference_key(&request.key).map_err(ExtensionError::Sanitize)? {
            PreferenceKeyTarget::Builtin(specification_item) => {
                validate_value_type(specification_item, &value)?;
                let item = PreferenceItem {
                    id: specification_item.id.clone(),
                    value: Some(value),
                    ..specification_item.clone()
                };
                preferences
                    .save(item)
                    .map_err(|error| ExtensionError::Sanitize(error.to_string()))?;
                if is_logging_key(&specification_item.id) {
                    self.state_manager.sync_logging_preferences();
                }
            }
            PreferenceKeyTarget::Extension {
                full_key,
                package_name: target_package,
                preference_key,
            } => {
                let mut item = self
                    .lookup_extension_preference(full_key, target_package, preference_key)
                    .unwrap_or_else(|| PreferenceItem {
                        id: full_key.to_string(),
                        pref_type: PreferenceType::TextInputGroup as i32,
                        ..Default::default()
                    });
                if item.pref_type != PreferenceType::Unspecified as i32 {
                    validate_value_type(&item, &value)?;
                }
                item.value = Some(value);
                preferences
                    .save(item)
                    .map_err(|error| ExtensionError::Sanitize(error.to_string()))?;
                self.notify_extension_setting(target_package, preference_key);
            }
        }
        Ok(SetSettingResponse { success: true })
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn handle_reset_setting(
        &self,
        package_name: &str,
        request: ResetSettingRequest,
    ) -> Result<ResetSettingResponse, ExtensionError> {
        self.require_scope(package_name, ExtensionProviderScope::SettingsControls)?;
        let preferences = self.state_manager.get_preference_config();
        match resolve_user_preference_key(&request.key).map_err(ExtensionError::Sanitize)? {
            PreferenceKeyTarget::Builtin(specification_item) => {
                preferences
                    .remove(specification_item)
                    .map_err(|error| ExtensionError::Sanitize(error.to_string()))?;
                if is_logging_key(&specification_item.id) {
                    self.state_manager.sync_logging_preferences();
                }
            }
            PreferenceKeyTarget::Extension {
                full_key,
                package_name: target_package,
                preference_key,
            } => {
                let item = PreferenceItem {
                    id: full_key.to_string(),
                    ..Default::default()
                };
                preferences
                    .remove(&item)
                    .map_err(|error| ExtensionError::Sanitize(error.to_string()))?;
                self.notify_extension_setting(target_package, preference_key);
            }
        }
        Ok(ResetSettingResponse { success: true })
    }
}
