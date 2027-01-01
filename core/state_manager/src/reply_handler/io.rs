use std::time::{SystemTime, UNIX_EPOCH};

use extensions::ExtensionError;
use extensions_proto::moosync::types::{
    BatchHttpRequest, BatchHttpResponse, GetNetworkStatusResponse, GetProcessStatusRequest,
    GetProcessStatusResponse, KillProcessRequest, KillProcessResponse, OpenClientFdRequest,
    OpenClientFdResponse, ReadProcessStdoutRequest, ReadProcessStdoutResponse, ReadSockRequest,
    ReadSockResponse, SpawnProcessRequest, SpawnProcessResponse, SystemTimeRequest,
    SystemTimeResponse, WriteProcessStdinRequest, WriteProcessStdinResponse, WriteSockRequest,
    WriteSockResponse, WsCloseRequest, WsCloseResponse, WsConnectRequest, WsConnectResponse,
    WsSendRequest, WsSendResponse,
};
use tracing::Instrument;
use types::APP_VERSION;

use super::StateReplyHandler;

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn spawn_process(
    handler: &StateReplyHandler,
    package_name: &str,
    request: SpawnProcessRequest,
) -> Result<SpawnProcessResponse, ExtensionError> {
    handler
        .get_extension(package_name)?
        .process_manager
        .spawn_process(request)
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn write_process_stdin(
    handler: &StateReplyHandler,
    package_name: &str,
    request: WriteProcessStdinRequest,
) -> Result<WriteProcessStdinResponse, ExtensionError> {
    handler
        .get_extension(package_name)?
        .process_manager
        .write_process_stdin(request)
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn read_process_stdout(
    handler: &StateReplyHandler,
    package_name: &str,
    request: ReadProcessStdoutRequest,
) -> Result<ReadProcessStdoutResponse, ExtensionError> {
    handler
        .get_extension(package_name)?
        .process_manager
        .read_process_stdout(request)
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn kill_process(
    handler: &StateReplyHandler,
    package_name: &str,
    request: KillProcessRequest,
) -> Result<KillProcessResponse, ExtensionError> {
    handler
        .get_extension(package_name)?
        .process_manager
        .kill_process(request)
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn get_process_status(
    handler: &StateReplyHandler,
    package_name: &str,
    request: GetProcessStatusRequest,
) -> Result<GetProcessStatusResponse, ExtensionError> {
    handler
        .get_extension(package_name)?
        .process_manager
        .get_process_status(request)
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn ws_connect(
    handler: &StateReplyHandler,
    package_name: &str,
    request: WsConnectRequest,
) -> Result<WsConnectResponse, ExtensionError> {
    let extension = handler.get_extension(package_name)?;
    handler
        .runtime
        .block_on(async move { extension.ws_manager.ws_connect(request).await }.in_current_span())
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn ws_send(
    handler: &StateReplyHandler,
    package_name: &str,
    request: WsSendRequest,
) -> Result<WsSendResponse, ExtensionError> {
    let extension = handler.get_extension(package_name)?;
    handler
        .runtime
        .block_on(async move { extension.ws_manager.ws_send(request).await }.in_current_span())
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn ws_close(
    handler: &StateReplyHandler,
    package_name: &str,
    request: WsCloseRequest,
) -> Result<WsCloseResponse, ExtensionError> {
    let extension = handler.get_extension(package_name)?;
    handler
        .runtime
        .block_on(async move { extension.ws_manager.ws_close(request).await }.in_current_span())
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn open_client_fd(
    handler: &StateReplyHandler,
    package_name: &str,
    request: OpenClientFdRequest,
) -> Result<OpenClientFdResponse, ExtensionError> {
    handler
        .get_extension(package_name)?
        .socket_manager
        .open_client_fd(request)
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn write_sock(
    handler: &StateReplyHandler,
    package_name: &str,
    request: WriteSockRequest,
) -> Result<WriteSockResponse, ExtensionError> {
    handler
        .get_extension(package_name)?
        .socket_manager
        .write_sock(request)
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn read_sock(
    handler: &StateReplyHandler,
    package_name: &str,
    request: ReadSockRequest,
) -> Result<ReadSockResponse, ExtensionError> {
    handler
        .get_extension(package_name)?
        .socket_manager
        .read_sock(request)
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn batch_http_request(
    handler: &StateReplyHandler,
    package_name: &str,
    request: BatchHttpRequest,
) -> Result<BatchHttpResponse, ExtensionError> {
    let extension = handler.get_extension(package_name)?;
    handler.runtime.block_on(
        async move { extension.http_manager.batch_http_request(request).await }.in_current_span(),
    )
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn system_time(
    _handler: &StateReplyHandler,
    _package_name: &str,
    _request: SystemTimeRequest,
) -> Result<SystemTimeResponse, ExtensionError> {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| ExtensionError::Sanitize(error.to_string()))?
        .as_secs();
    Ok(SystemTimeResponse { timestamp })
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn open_external_url(
    #[cfg_attr(not(target_os = "android"), allow(unused_variables))] handler: &StateReplyHandler,
    url: String,
) -> Result<bool, ExtensionError> {
    #[cfg(target_os = "android")]
    let result = handler.state_manager.get_android_context().open_url(&url);
    #[cfg(target_os = "ios")]
    let result = if ios_bridge::open_url(&url) {
        Ok(())
    } else {
        Err("no app can open this URL")
    };
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let result = open::that_detached(&url);
    match result {
        Ok(()) => Ok(true),
        Err(error) => {
            tracing::error!("Failed to open external URL '{}': {:?}", url, error);
            Ok(false)
        }
    }
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn extensions_updated(handler: &StateReplyHandler) -> Result<(), ExtensionError> {
    let state_manager = handler.state_manager.clone();
    handler.runtime.spawn(
        async move {
            state_manager
                .get_extension_handler()
                .trigger_extensions_updated();
        }
        .in_current_span(),
    );
    Ok(())
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn get_app_version() -> Result<String, ExtensionError> { Ok(APP_VERSION.to_string()) }

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn get_network_status(
    handler: &StateReplyHandler,
) -> Result<GetNetworkStatusResponse, ExtensionError> {
    Ok(GetNetworkStatusResponse {
        is_online: handler.network_status.is_online(),
    })
}
