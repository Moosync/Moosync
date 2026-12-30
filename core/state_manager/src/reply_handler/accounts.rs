use std::sync::Arc;

use extensions::{Extension, ExtensionError};
use extensions_proto::moosync::types::{
    ExtensionAccountDetail, ExtensionProviderScope, ListAllAccountsRequest,
    ListAllAccountsResponse, PerformAccountLoginRequest, PerformAccountLogoutRequest,
    PerformAccountLogoutResponse, StartAccountLoginRequest, StartAccountLoginResponse,
    SubmitOauthCallbackRequest, SubmitOauthCallbackResponse,
};
use tracing::Instrument;

use super::StateReplyHandler;

#[tracing::instrument(level = "debug", skip_all)]
fn resolve_account_target(
    handler: &StateReplyHandler,
    provider: &str,
    account_id: Option<String>,
) -> Result<(Arc<Extension>, String), ExtensionError> {
    let extension = handler.get_extension(provider)?;
    let resolved_id = extension.resolve_account_id(account_id).ok_or_else(|| {
        ExtensionError::Sanitize(format!("Extension '{provider}' exposes no accounts"))
    })?;
    Ok((extension, resolved_id))
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn register_oauth(
    handler: &StateReplyHandler,
    package_name: &str,
    url: String,
) -> Result<bool, ExtensionError> {
    handler
        .state_manager
        .get_oauth_manager()
        .register_path(package_name.to_string(), url);
    Ok(true)
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn set_account(
    handler: &StateReplyHandler,
    package_name: &str,
    account: ExtensionAccountDetail,
) -> Result<bool, ExtensionError> {
    let extension_handler = handler.state_manager.get_extension_handler();
    tracing::debug!("Setting account {:?} for {}", account, package_name);
    if !account.logged_in {
        let database = handler.state_manager.get_database();
        let package_owned = package_name.to_string();
        if let Err(error) = handler.runtime.block_on(
            async move { database.remove_extension_cache(&package_owned).await }.in_current_span(),
        ) {
            tracing::error!(
                "Failed to clear extension cache on logout for {}: {:?}",
                package_name,
                error
            );
        }
    }
    let extension = extension_handler.get_extension(package_name)?;
    let account_id = account.id.clone();
    extension.set_account(account);
    extension_handler.trigger_accounts_updated(Some(account_id));
    Ok(true)
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn list_all_accounts(
    handler: &StateReplyHandler,
    package_name: &str,
    _request: ListAllAccountsRequest,
) -> Result<ListAllAccountsResponse, ExtensionError> {
    handler.require_scope(package_name, ExtensionProviderScope::AccountManagement)?;
    let mut accounts = Vec::new();
    for extension in handler
        .state_manager
        .get_extension_handler()
        .get_active_extensions()
    {
        accounts.extend(extension.get_accounts());
    }
    Ok(ListAllAccountsResponse { accounts })
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn start_account_login(
    handler: &StateReplyHandler,
    package_name: &str,
    request: StartAccountLoginRequest,
) -> Result<StartAccountLoginResponse, ExtensionError> {
    handler.require_scope(package_name, ExtensionProviderScope::AccountManagement)?;
    let (extension, account_id) =
        resolve_account_target(handler, &request.provider, request.account_id)?;
    let response = handler.runtime.block_on(
        async move {
            extension
                .perform_account_login(PerformAccountLoginRequest {
                    account_id,
                    login_status: true,
                })
                .await
        }
        .in_current_span(),
    )?;
    Ok(StartAccountLoginResponse {
        response: Some(response),
    })
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn perform_account_logout(
    handler: &StateReplyHandler,
    package_name: &str,
    request: PerformAccountLogoutRequest,
) -> Result<PerformAccountLogoutResponse, ExtensionError> {
    handler.require_scope(package_name, ExtensionProviderScope::AccountManagement)?;
    let (extension, account_id) =
        resolve_account_target(handler, &request.provider, request.account_id)?;
    handler.runtime.block_on(
        async move {
            extension
                .perform_account_login(PerformAccountLoginRequest {
                    account_id,
                    login_status: false,
                })
                .await
        }
        .in_current_span(),
    )?;
    Ok(PerformAccountLogoutResponse { success: true })
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn submit_oauth_callback(
    handler: &StateReplyHandler,
    package_name: &str,
    request: SubmitOauthCallbackRequest,
) -> Result<SubmitOauthCallbackResponse, ExtensionError> {
    handler.require_scope(package_name, ExtensionProviderScope::AccountManagement)?;
    let oauth_manager = handler.state_manager.get_oauth_manager();
    let processed = handler
        .runtime
        .block_on(
            async move {
                oauth_manager
                    .handle_oauth_callback(&request.callback_url)
                    .await
            }
            .in_current_span(),
        )
        .map_err(|error| ExtensionError::Sanitize(error.to_string()))?;
    Ok(SubmitOauthCallbackResponse {
        extra_content: processed.extra_content,
    })
}
