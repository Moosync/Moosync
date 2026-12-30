use std::sync::Arc;

use extensions::{Extension, ExtensionError};
use extensions_proto::moosync::types::{
    ExtensionProviderScope, ListAllAccountsRequest, ListAllAccountsResponse,
    PerformAccountLoginRequest, PerformAccountLogoutRequest, PerformAccountLogoutResponse,
    StartAccountLoginRequest, StartAccountLoginResponse, SubmitOauthCallbackRequest,
    SubmitOauthCallbackResponse,
};
use tracing::Instrument;

use crate::reply_handler::StateReplyHandler;

impl StateReplyHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    fn resolve_account_target(
        &self,
        provider: &str,
        account_id: Option<String>,
    ) -> Result<(Arc<Extension>, String), ExtensionError> {
        let extension = self
            .state_manager
            .get_extension_handler()
            .get_extension(provider)?;
        let resolved_id = extension.resolve_account_id(account_id).ok_or_else(|| {
            ExtensionError::Sanitize(format!("Extension '{provider}' exposes no accounts"))
        })?;
        Ok((extension, resolved_id))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn handle_list_all_accounts(
        &self,
        package_name: &str,
        _request: ListAllAccountsRequest,
    ) -> Result<ListAllAccountsResponse, ExtensionError> {
        self.require_scope(package_name, ExtensionProviderScope::AccountManagement)?;
        let mut accounts = Vec::new();
        for extension in self
            .state_manager
            .get_extension_handler()
            .get_active_extensions()
        {
            accounts.extend(extension.get_accounts());
        }
        Ok(ListAllAccountsResponse { accounts })
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn handle_start_account_login(
        &self,
        package_name: &str,
        request: StartAccountLoginRequest,
    ) -> Result<StartAccountLoginResponse, ExtensionError> {
        self.require_scope(package_name, ExtensionProviderScope::AccountManagement)?;
        let (extension, account_id) =
            self.resolve_account_target(&request.provider, request.account_id)?;
        let response = self.runtime.block_on(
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
    pub(crate) fn handle_perform_account_logout(
        &self,
        package_name: &str,
        request: PerformAccountLogoutRequest,
    ) -> Result<PerformAccountLogoutResponse, ExtensionError> {
        self.require_scope(package_name, ExtensionProviderScope::AccountManagement)?;
        let (extension, account_id) =
            self.resolve_account_target(&request.provider, request.account_id)?;
        self.runtime.block_on(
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
    pub(crate) fn handle_submit_oauth_callback(
        &self,
        package_name: &str,
        request: SubmitOauthCallbackRequest,
    ) -> Result<SubmitOauthCallbackResponse, ExtensionError> {
        self.require_scope(package_name, ExtensionProviderScope::AccountManagement)?;
        let oauth_manager = self.state_manager.get_oauth_manager();
        let processed = self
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
}
