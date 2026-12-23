use std::collections::{HashMap, HashSet};

use extensions_proto::moosync::types::{
    CapturedWebviewKey, ExtensionManifest, WebviewKeyPermission, WebviewKeySelector,
    WebviewLoginConfig,
};
use url::Url;

use crate::{
    errors::OauthError,
    webview::models::{
        CapturedKeyRecord, WebviewKeyRule, WebviewLoginSpec, WebviewStorageType, WebviewThemeColors,
    },
};

/// Parses and canonicalizes an exact `https://` origin (or `http://localhost` / `127.0.0.1`).
///
/// # Examples
/// ```ignore
/// let origin = normalize_origin("https://music.example.com/login?foo=bar").unwrap();
/// assert_eq!(origin, "https://music.example.com");
/// ```
#[tracing::instrument(level = "debug", skip_all)]
pub fn normalize_origin(raw: &str) -> Result<String, OauthError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('*') {
        return Err(OauthError::InvalidOrigin(raw.to_string()));
    }
    let parsed = Url::parse(trimmed).map_err(|_| OauthError::InvalidOrigin(raw.to_string()))?;
    let Some(host) = parsed.host_str() else {
        return Err(OauthError::InvalidOrigin(raw.to_string()));
    };
    let is_localhost = host == "localhost" || host == "127.0.0.1";
    let valid_scheme = parsed.scheme() == "https" || (parsed.scheme() == "http" && is_localhost);
    if !valid_scheme || host.contains('*') {
        return Err(OauthError::InvalidOrigin(raw.to_string()));
    }
    let port_suffix = parsed
        .port()
        .map(|port| format!(":{port}"))
        .unwrap_or_default();
    Ok(format!("{}://{}{}", parsed.scheme(), host, port_suffix))
}

#[tracing::instrument(level = "debug", skip_all)]
fn normalize_optional_field(raw: Option<&String>) -> Option<String> {
    raw.map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

#[tracing::instrument(level = "debug", skip_all)]
fn validate_indexed_db_fields(
    storage: WebviewStorageType,
    key: &str,
    database: Option<&String>,
    store: Option<&String>,
) -> Result<(Option<String>, Option<String>), OauthError> {
    let normalized_db = normalize_optional_field(database);
    let normalized_store = normalize_optional_field(store);
    match storage {
        WebviewStorageType::IndexedDb => {
            if normalized_db.is_none() || normalized_store.is_none() {
                return Err(OauthError::MissingIndexedDbTarget(key.to_string()));
            }
            Ok((normalized_db, normalized_store))
        }
        WebviewStorageType::Cookie | WebviewStorageType::LocalStorage => {
            if normalized_db.is_some() || normalized_store.is_some() {
                return Err(OauthError::UnexpectedIndexedDbTarget(key.to_string()));
            }
            Ok((None, None))
        }
    }
}

/// Validates manifest-declared WebView capture permissions and rejects
/// duplicates or missing justifications.
#[tracing::instrument(level = "debug", skip_all)]
pub fn validate_manifest_webview_keys(
    permissions: &[WebviewKeyPermission],
) -> Result<Vec<WebviewKeyRule>, OauthError> {
    let mut rules = Vec::with_capacity(permissions.len());
    let mut seen = HashSet::with_capacity(permissions.len());

    for permission in permissions {
        let origin = normalize_origin(&permission.origin)?;
        let key = permission.key.trim().to_string();
        if key.is_empty() {
            return Err(OauthError::EmptyKey(origin));
        }
        let justification = permission.justification.trim().to_string();
        if justification.is_empty() {
            return Err(OauthError::MissingJustification { origin, key });
        }
        let storage = WebviewStorageType::from_proto(permission.storage);
        let (database, store) = validate_indexed_db_fields(
            storage,
            &key,
            permission.database.as_ref(),
            permission.store.as_ref(),
        )?;

        let dedup_key = (
            storage,
            origin.clone(),
            database.clone(),
            store.clone(),
            key.clone(),
        );
        if !seen.insert(dedup_key) {
            return Err(OauthError::DuplicateKey(format!("{origin}:{key}")));
        }

        rules.push(WebviewKeyRule {
            storage,
            origin,
            key,
            database,
            store,
            justification,
        });
    }

    Ok(rules)
}

#[tracing::instrument(level = "debug", skip_all)]
fn validate_completion_url_prefix(raw: Option<&String>) -> Result<Option<String>, OauthError> {
    let Some(prefix) = normalize_optional_field(raw) else {
        return Ok(None);
    };
    if prefix.starts_with("moosync://") {
        return Ok(Some(prefix));
    }
    let _ = normalize_origin(&prefix)
        .map_err(|_| OauthError::InvalidCompletionUrlPrefix(prefix.clone()))?;
    Ok(Some(prefix))
}

#[tracing::instrument(level = "debug", skip_all)]
fn select_allowed_keys(
    declared_rules: &[WebviewKeyRule],
    selectors: &[WebviewKeySelector],
) -> Result<Vec<WebviewKeyRule>, OauthError> {
    if selectors.is_empty() {
        return Ok(declared_rules.to_vec());
    }

    let lookup: HashMap<_, &WebviewKeyRule> = declared_rules
        .iter()
        .map(|rule| (rule.identity_key(), rule))
        .collect();
    let mut selected = Vec::with_capacity(selectors.len());
    let mut seen = HashSet::with_capacity(selectors.len());

    for selector in selectors {
        let origin = normalize_origin(&selector.origin)?;
        let key = selector.key.trim().to_string();
        if key.is_empty() {
            return Err(OauthError::EmptyKey(origin));
        }
        let storage = WebviewStorageType::from_proto(selector.storage);
        let (database, store) = validate_indexed_db_fields(
            storage,
            &key,
            selector.database.as_ref(),
            selector.store.as_ref(),
        )?;
        let identity = (
            storage,
            origin.as_str(),
            database.as_deref(),
            store.as_deref(),
            key.as_str(),
        );
        let Some(matched_rule) = lookup.get(&identity) else {
            return Err(OauthError::UndeclaredWebviewKey { origin, key });
        };
        if seen.insert(matched_rule.identity_key()) {
            selected.push((*matched_rule).clone());
        }
    }

    Ok(selected)
}

/// Builds a validated `WebviewLoginSpec` strictly bounded by
/// `manifest.permissions.webview_keys`.
///
/// # Examples
/// ```ignore
/// let spec = resolve_login_spec(&manifest, "https://music.example.com/login", &config, theme)?;
/// ```
#[tracing::instrument(level = "debug", skip_all)]
pub fn resolve_login_spec(
    manifest: &ExtensionManifest,
    login_url: &str,
    config: &WebviewLoginConfig,
    theme: WebviewThemeColors,
) -> Result<WebviewLoginSpec, OauthError> {
    let trimmed_login_url = login_url.trim();
    let _ = normalize_origin(trimmed_login_url)?;

    let declared_permissions = manifest
        .permissions
        .as_ref()
        .map(|permissions| permissions.webview_keys.as_slice())
        .unwrap_or(&[]);
    let declared_rules = validate_manifest_webview_keys(declared_permissions)?;
    let allowed_keys = select_allowed_keys(&declared_rules, &config.keys)?;
    let completion_url_prefix =
        validate_completion_url_prefix(config.completion_url_prefix.as_ref())?;

    if allowed_keys.is_empty() && completion_url_prefix.is_none() {
        return Err(OauthError::EmptyLoginSpec);
    }

    let extension_name = if manifest.display_name.trim().is_empty() {
        manifest.package_name.clone()
    } else {
        manifest.display_name.clone()
    };

    Ok(WebviewLoginSpec {
        package_name: manifest.package_name.clone(),
        extension_name,
        login_url: trimmed_login_url.to_string(),
        completion_url_prefix,
        auto_complete_on_keys: config.auto_complete_on_keys.unwrap_or(true),
        user_agent: normalize_optional_field(config.user_agent.as_ref()),
        allowed_keys,
        theme,
    })
}

/// Retains only captured entries matching an exact rule in `allowed`,
/// deduplicated (last non-empty wins).
#[tracing::instrument(level = "debug", skip_all)]
pub fn filter_captured_keys(
    allowed: &[WebviewKeyRule],
    raw: Vec<CapturedKeyRecord>,
) -> Vec<CapturedWebviewKey> {
    let allowed_set: HashSet<_> = allowed.iter().map(WebviewKeyRule::identity_key).collect();
    let mut ordered_keys = Vec::new();
    let mut latest_values: HashMap<_, CapturedWebviewKey> = HashMap::new();

    for record in raw {
        if record.value.is_empty() {
            // Skip empty captured values without overwriting prior matches.
        } else if let Ok(origin) = normalize_origin(&record.origin) {
            let identity = (
                record.storage,
                origin.clone(),
                record.database.clone(),
                record.store.clone(),
                record.key.clone(),
            );
            let borrowed = (
                identity.0,
                identity.1.as_str(),
                identity.2.as_deref(),
                identity.3.as_deref(),
                identity.4.as_str(),
            );
            if allowed_set.contains(&borrowed) {
                if !latest_values.contains_key(&identity) {
                    ordered_keys.push(identity.clone());
                }
                latest_values.insert(identity, record.into_proto(origin));
            } else {
                tracing::warn!(
                    "Dropping undeclared WebView key '{}' for origin '{}'",
                    record.key,
                    origin
                );
            }
        } else {
            tracing::warn!(
                "Dropping captured WebView key with invalid origin: {}",
                record.origin
            );
        }
    }

    ordered_keys
        .into_iter()
        .filter_map(|key| latest_values.remove(&key))
        .collect()
}
