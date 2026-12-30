use std::{
    collections::{HashMap, HashSet},
    env,
    fmt::Debug,
    fs,
    path::{Path, PathBuf},
    process,
    str::FromStr,
    sync::{
        Arc, Condvar, Mutex, MutexGuard, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use extensions_proto::moosync::types::{
    Error as MainCommandError, ExtensionCommand, ExtensionCommandResponse, MainCommand,
    MainCommandResponse, ManifestPermissions, main_command_response,
};
use extism::{
    CancelHandle, CompiledPlugin, Error as ExtismError, Manifest, PTR, Plugin, PluginBuilder,
    UserData, Wasm, host_fn,
};
use extism_convert::Prost;
use tokio::sync::oneshot;
use tracing::Span;
#[cfg(any(target_os = "ios", test))]
use wasmtime::Config;

use crate::{
    cache::ExtensionMemoryCache,
    context::{DispatchCommand, ExtensionContext, HostCommandContext, ReplyHandler},
    errors::ExtensionError,
    extension::Extension,
    extension_data_dir,
    models::SanitizeCommand,
    panic_payload_message,
    process::ExtensionProcessManager,
    resolve_path_vars,
    sanitize::Sanitize,
    socket::SocketManager,
    websocket::WsManager,
};

const HANDLE_EXTENSION_COMMAND: &str = "handle_extension_command";
const WASM_TRAP_EXIT_CODE: i32 = 134;
const MAX_CONSECUTIVE_RECOVERIES: u32 = 5;
const RECOVERY_COOLDOWN: Duration = Duration::from_secs(30);

#[tracing::instrument(level = "trace", skip_all)]
fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let y = i64::from(year) - if month <= 2 { 1 } else { 0 };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(month);
    let d = i64::from(day);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(unix)]
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn local_timezone_offset_minutes() -> i32 {
    #[repr(C)]
    struct CTm {
        tm_sec: i32,
        tm_min: i32,
        tm_hour: i32,
        tm_mday: i32,
        tm_mon: i32,
        tm_year: i32,
        tm_wday: i32,
        tm_yday: i32,
        tm_isdst: i32,
        tm_gmtoff: isize,
        tm_zone: *const u8,
    }

    impl CTm {
        #[tracing::instrument(level = "trace", skip_all)]
        fn zeroed() -> Self {
            Self {
                tm_sec: 0,
                tm_min: 0,
                tm_hour: 0,
                tm_mday: 0,
                tm_mon: 0,
                tm_year: 0,
                tm_wday: 0,
                tm_yday: 0,
                tm_isdst: 0,
                tm_gmtoff: 0,
                tm_zone: std::ptr::null(),
            }
        }
    }

    unsafe extern "C" {
        fn time(t: *mut i64) -> i64;
        fn localtime_r(timep: *const i64, result: *mut CTm) -> *mut CTm;
        fn gmtime_r(timep: *const i64, result: *mut CTm) -> *mut CTm;
    }

    let mut now = 0_i64;
    let mut local = CTm::zeroed();
    let mut utc = CTm::zeroed();
    unsafe {
        time(&mut now);
        if localtime_r(&now, &mut local).is_null() || gmtime_r(&now, &mut utc).is_null() {
            return 0;
        }
    }

    let local_days = days_from_civil(
        local.tm_year + 1900,
        (local.tm_mon + 1).max(1) as u32,
        local.tm_mday.max(1) as u32,
    );
    let utc_days = days_from_civil(
        utc.tm_year + 1900,
        (utc.tm_mon + 1).max(1) as u32,
        utc.tm_mday.max(1) as u32,
    );
    let offset = (local_days - utc_days) * 1_440
        + i64::from(local.tm_hour - utc.tm_hour) * 60
        + i64::from(local.tm_min - utc.tm_min);
    (offset as i32).clamp(-720, 840)
}

#[cfg(windows)]
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn local_timezone_offset_minutes() -> i32 {
    #[repr(C)]
    struct SystemTime {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }

    #[repr(C)]
    struct TimeZoneInformation {
        bias: i32,
        standard_name: [u16; 32],
        standard_date: SystemTime,
        standard_bias: i32,
        daylight_name: [u16; 32],
        daylight_date: SystemTime,
        daylight_bias: i32,
    }

    unsafe extern "system" {
        fn GetTimeZoneInformation(lp_time_zone_information: *mut TimeZoneInformation) -> u32;
    }

    let mut info = unsafe { std::mem::zeroed::<TimeZoneInformation>() };
    let zone_id = unsafe { GetTimeZoneInformation(&mut info) };
    let extra_bias = match zone_id {
        1 => info.standard_bias,
        2 => info.daylight_bias,
        _ => 0,
    };
    (-(info.bias + extra_bias)).clamp(-720, 840)
}

#[cfg(not(any(unix, windows)))]
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn local_timezone_offset_minutes() -> i32 { 0 }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PluginFailureKind {
    ApplicationError,
    Interrupted,
    Trapped,
}

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn classify_extism_error(exit_code: i32, was_cancelled: bool) -> PluginFailureKind {
    if exit_code == WASM_TRAP_EXIT_CODE && was_cancelled {
        return PluginFailureKind::Interrupted;
    }
    if exit_code == WASM_TRAP_EXIT_CODE || exit_code > 0 {
        return PluginFailureKind::Trapped;
    }
    PluginFailureKind::ApplicationError
}

struct MainCommandUserData {
    package_name: String,
    reply_handler: Arc<dyn ReplyHandler>,
    memory_cache: Arc<Mutex<ExtensionMemoryCache>>,
}

host_fn!(send_main_command(user_data: MainCommandUserData; command_wrapper: Prost<MainCommand>) {
    let user_data_arc = user_data.get()?;
    let (package_name, reply_handler, memory_cache) = {
        let data = user_data_arc.lock().unwrap();
        (
            data.package_name.clone(),
            data.reply_handler.clone(),
            data.memory_cache.clone(),
        )
    };

    let mut command = command_wrapper.0;
    if let Err(error) = command.sanitize(&package_name) {
        return Ok(Prost(MainCommandResponse {
            response: Some(main_command_response::Response::Error(MainCommandError {
                message: error.to_string()
            })),
        }));
    }

    tracing::debug!("Sending command {:?} from {}", command, package_name);
    let runtime_handle = reply_handler.get_runtime_handle();
    let _runtime_guard = runtime_handle.as_ref().map(|handle| handle.enter());
    let context = HostCommandContext {
        reply_handler: reply_handler.as_ref(),
        package_name: &package_name,
        memory_cache: &memory_cache,
    };
    let response = match command.command {
        Some(cmd) => cmd.dispatch(&context),
        None => Err(ExtensionError::MissingCommand),
    };

    let result = response.map(|resp| MainCommandResponse {
        response: Some(resp),
    });

    tracing::debug!("command returning to {}", package_name);

    match result {
        Ok(response) => Ok(Prost(response)),
        Err(error) => Ok(Prost(MainCommandResponse {
            response: Some(main_command_response::Response::Error(MainCommandError {
                message: error.to_string()
            })),
        })),
    }
});

static COMPILE_LIMIT: Mutex<usize> = Mutex::new(0);
static COMPILE_CONDVAR: Condvar = Condvar::new();
pub(crate) const MAX_CONCURRENT_COMPILATIONS: usize = 5;

pub(crate) struct CompileSlotGuard;

impl CompileSlotGuard {
    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn acquire() -> Self {
        let mut count = match COMPILE_LIMIT.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        while *count >= MAX_CONCURRENT_COMPILATIONS {
            count = match COMPILE_CONDVAR.wait(count) {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
        }
        *count += 1;
        Self
    }
}

impl Drop for CompileSlotGuard {
    fn drop(&mut self) {
        let mut count = match COMPILE_LIMIT.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        *count = count.saturating_sub(1);
        COMPILE_CONDVAR.notify_one();
    }
}

/// iOS forbids generating native code at runtime, so extensions run in
/// Wasmtime's Pulley interpreter. Its bounds checks are explicit because apps
/// get too little address space to reserve 4 GiB with guard pages per memory,
/// and 64-bit Wasmtime also defaults to 2 GiB growth reservations for linear
/// memories and GC heaps.
#[cfg(any(target_os = "ios", test))]
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn interpreter_config() -> Result<Config, ExtensionError> {
    const MEMORY_GROWTH_RESERVATION_BYTES: u64 = 16 * 1024 * 1024;
    const GC_HEAP_INITIAL_SIZE_BYTES: u64 = 1024 * 1024;
    const GC_HEAP_GROWTH_RESERVATION_BYTES: u64 = 16 * 1024 * 1024;

    let mut config = Config::new();
    config
        .target("pulley64")
        .map_err(|err| ExtensionError::Extism(ExtismError::msg(err.to_string())))?;
    config
        .signals_based_traps(false)
        .memory_reservation(0)
        .memory_reservation_for_growth(MEMORY_GROWTH_RESERVATION_BYTES)
        .memory_guard_size(0)
        .gc_heap_initial_size(GC_HEAP_INITIAL_SIZE_BYTES)
        .gc_heap_reservation(0)
        .gc_heap_reservation_for_growth(GC_HEAP_GROWTH_RESERVATION_BYTES)
        .gc_heap_guard_size(0);
    Ok(config)
}

struct ManagedPlugin {
    plugin: Plugin,
    process_manager: Arc<ExtensionProcessManager>,
    socket_manager: Arc<SocketManager>,
    ws_manager: Arc<WsManager>,
}

impl Drop for ManagedPlugin {
    #[tracing::instrument(level = "debug", skip_all)]
    fn drop(&mut self) {
        self.process_manager.kill_all();
        self.socket_manager.close_all();
        self.ws_manager.close_all();
    }
}

struct PluginState {
    plugin: Option<ManagedPlugin>,
    consecutive_trap_recoveries: u32,
    cooldown_until: Option<Instant>,
}

struct RecoveryContext {
    compiled: Arc<CompiledPlugin>,
    state: Arc<Mutex<PluginState>>,
    cancel_handle: Arc<Mutex<CancelHandle>>,
    package_name: String,
    process_manager: Arc<ExtensionProcessManager>,
    socket_manager: Arc<SocketManager>,
    ws_manager: Arc<WsManager>,
}

enum InvokeOutcome {
    Completed(Box<Result<ExtensionCommandResponse, ExtensionError>>),
    RetryAfterTrap,
}

pub struct ExtismContext {
    compiled: Arc<CompiledPlugin>,
    state: Arc<Mutex<PluginState>>,
    cancel_handle: Arc<Mutex<CancelHandle>>,
    package_name: String,
    process_manager: Arc<ExtensionProcessManager>,
    socket_manager: Arc<SocketManager>,
    ws_manager: Arc<WsManager>,
}

impl Debug for ExtismContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExtismContext")
            .field("package_name", &self.package_name)
            .finish()
    }
}

impl TryFrom<&Extension> for Arc<ExtismContext> {
    type Error = ExtensionError;

    #[tracing::instrument(level = "debug", skip_all)]
    fn try_from(extension: &Extension) -> Result<Self, Self::Error> {
        let manifest = &extension.manifest;
        let url = Wasm::file(manifest.extension_entry.clone());
        let mut plugin_manifest = Manifest::new([url]);

        let package_name = manifest.package_name.clone();
        let ext_cache_dir = extension.cache_path.join("extensions").join(&package_name);

        if let Err(error) = fs::create_dir_all(&ext_cache_dir) {
            tracing::error!(
                "Failed to create cache dir for extension {}: {:?}",
                package_name,
                error
            );
        }

        if let Some(permissions) = &manifest.permissions {
            let ext_dir = Path::new(&manifest.extension_entry).parent();
            let ext_data_dir = ext_dir.and_then(|dir| extension_data_dir(dir, &package_name));
            let allowed_paths = ExtismContext::get_allowed_paths(
                permissions,
                &ext_cache_dir,
                ext_dir,
                ext_data_dir.as_deref(),
            );
            plugin_manifest = plugin_manifest
                .with_allowed_hosts(permissions.hosts.iter().map(|h| h.host.clone()))
                .with_allowed_paths(allowed_paths.into_iter())
                .with_config_key("pid", format!("{}", process::id()));
        }

        plugin_manifest = plugin_manifest
            .with_config_key("os", env::consts::OS)
            .with_config_key("arch", env::consts::ARCH)
            .with_config_key(
                "tz_offset_minutes",
                local_timezone_offset_minutes().to_string(),
            );

        let user_data = UserData::new(MainCommandUserData {
            package_name: package_name.clone(),
            reply_handler: extension.reply_handler.clone(),
            memory_cache: extension.memory_cache.clone(),
        });

        let (compiled, plugin) = match ExtismContext::compile_and_instantiate(
            &extension.cache_path,
            plugin_manifest,
            user_data,
        ) {
            Ok(pair) => pair,
            Err(error) => {
                let err_msg = format!("Failed to build plugin: {}", error);
                tracing::error!(
                    "Failed to build extension plugin {}: {}",
                    package_name,
                    err_msg
                );
                let _ = extension.error.set(err_msg.clone());
                extension.context.set(Err(err_msg));
                return Err(error);
            }
        };

        let cancel_handle = Arc::new(Mutex::new(plugin.cancel_handle()));
        let managed = ManagedPlugin {
            plugin,
            process_manager: Arc::clone(&extension.process_manager),
            socket_manager: Arc::clone(&extension.socket_manager),
            ws_manager: Arc::clone(&extension.ws_manager),
        };
        let state = Arc::new(Mutex::new(PluginState {
            plugin: Some(managed),
            consecutive_trap_recoveries: 0,
            cooldown_until: None,
        }));
        let context = Arc::new(ExtismContext {
            compiled,
            state: Arc::clone(&state),
            cancel_handle,
            package_name: package_name.clone(),
            process_manager: Arc::clone(&extension.process_manager),
            socket_manager: Arc::clone(&extension.socket_manager),
            ws_manager: Arc::clone(&extension.ws_manager),
        });

        let package_name_clone = package_name.clone();
        let reply_handler_clone = extension.reply_handler.clone();
        let error_holder = extension.error.clone();
        let context_holder = extension.context.clone();
        let has_started = extension.has_started.clone();
        let context_clone = context.clone();
        thread::spawn(move || {
            let mut plugin_state = lock_plugin_state(&state, &package_name_clone);
            tracing::debug!("Calling entry on {:?}", package_name_clone);
            if let Some(managed) = plugin_state.plugin.as_mut()
                && managed.plugin.function_exists("entry")
                && let Err(error) = managed.plugin.call::<(), ()>("entry", ())
            {
                tracing::error!("Failed to call extension entry: {:?}", error);
                let err_msg = format!("Failed to start: {}", error);
                let _ = error_holder.set(err_msg.clone());
                context_holder.set(Err(err_msg));
                let _ = reply_handler_clone.extensions_updated(&package_name_clone);
                return;
            }
            has_started.store(true, Ordering::SeqCst);
            context_holder.set(Ok(context_clone));
            let _ = reply_handler_clone.extensions_updated(&package_name_clone);
        });

        Ok(context)
    }
}

#[tracing::instrument(level = "trace", skip_all)]
fn lock_plugin_state<'a>(
    state: &'a Mutex<PluginState>,
    package_name: &str,
) -> MutexGuard<'a, PluginState> {
    match state.lock() {
        Ok(guard) => guard,
        Err(poisoned) => {
            tracing::error!(
                "Plugin state mutex for {} was poisoned; discarding instance",
                package_name
            );
            let mut guard = poisoned.into_inner();
            guard.plugin = None;
            guard
        }
    }
}

#[tracing::instrument(level = "trace", skip_all)]
fn lock_cancel_handle(cancel_handle: &Mutex<CancelHandle>) -> MutexGuard<'_, CancelHandle> {
    match cancel_handle.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

#[tracing::instrument(level = "trace", skip_all)]
fn update_cancel_handle(cancel_handle: &Mutex<CancelHandle>, new_handle: CancelHandle) {
    let mut guard = lock_cancel_handle(cancel_handle);
    *guard = new_handle;
}

struct ExecutingCallGuard<'a> {
    cancel_handle: &'a Mutex<CancelHandle>,
    executing: &'a AtomicBool,
}

impl<'a> ExecutingCallGuard<'a> {
    #[tracing::instrument(level = "trace", skip_all)]
    fn enter(
        cancel_handle: &'a Mutex<CancelHandle>,
        cancelled: &AtomicBool,
        executing: &'a AtomicBool,
    ) -> Option<Self> {
        let _guard = lock_cancel_handle(cancel_handle);
        if cancelled.load(Ordering::SeqCst) {
            return None;
        }
        executing.store(true, Ordering::SeqCst);
        Some(Self {
            cancel_handle,
            executing,
        })
    }
}

impl Drop for ExecutingCallGuard<'_> {
    #[tracing::instrument(level = "trace", skip_all)]
    fn drop(&mut self) {
        let _guard = lock_cancel_handle(self.cancel_handle);
        self.executing.store(false, Ordering::SeqCst);
    }
}

impl RecoveryContext {
    #[tracing::instrument(level = "debug", skip_all)]
    fn check_cooldown(&self, state: &mut PluginState) -> Result<(), ExtensionError> {
        let Some(until) = state.cooldown_until else {
            return Ok(());
        };
        if Instant::now() < until {
            tracing::error!(
                "Extension {} is in trap recovery cooldown; refusing to rebuild",
                self.package_name
            );
            return Err(ExtensionError::PluginTrapped {
                package_name: self.package_name.clone(),
                reason: "repeated WASM traps triggered recovery cooldown".to_string(),
            });
        }
        state.cooldown_until = None;
        state.consecutive_trap_recoveries = 0;
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn rebuild_plugin(&self, state: &mut PluginState) -> Result<(), ExtensionError> {
        state.plugin = None;
        self.check_cooldown(state)?;

        let mut plugin = Plugin::new_from_compiled(&self.compiled)?;
        update_cancel_handle(&self.cancel_handle, plugin.cancel_handle());

        if plugin.function_exists("entry")
            && let Err(error) = plugin.call::<(), ()>("entry", ())
        {
            tracing::error!(
                "Failed to call entry while recreating extension {}: {:?}",
                self.package_name,
                error
            );
            return Err(ExtensionError::Extism(error));
        }

        tracing::info!(
            "Recreated extension {} with new plugin id {:?}",
            self.package_name,
            plugin.id
        );
        state.plugin = Some(ManagedPlugin {
            plugin,
            process_manager: Arc::clone(&self.process_manager),
            socket_manager: Arc::clone(&self.socket_manager),
            ws_manager: Arc::clone(&self.ws_manager),
        });
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn record_trap_failure(&self, state: &mut PluginState) {
        state.plugin = None;
        state.consecutive_trap_recoveries += 1;
        if state.consecutive_trap_recoveries >= MAX_CONSECUTIVE_RECOVERIES {
            state.cooldown_until = Some(Instant::now() + RECOVERY_COOLDOWN);
            tracing::error!(
                "Extension {} reached {} consecutive WASM traps; entering {:?} cooldown",
                self.package_name,
                state.consecutive_trap_recoveries,
                RECOVERY_COOLDOWN
            );
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn handle_call_error(
        &self,
        state: &mut PluginState,
        error: ExtismError,
        exit_code: i32,
        cancelled: &AtomicBool,
        attempt: u8,
    ) -> InvokeOutcome {
        let was_cancelled = cancelled.load(Ordering::SeqCst);
        match classify_extism_error(exit_code, was_cancelled) {
            PluginFailureKind::Interrupted => {
                tracing::warn!(
                    "Extension {} call interrupted (exit_code={}): {:?}; recreating plugin in background",
                    self.package_name,
                    exit_code,
                    error
                );
                if let Err(rebuild_err) = self.rebuild_plugin(state) {
                    tracing::error!(
                        "Failed to recreate extension {} after interrupt: {:?}",
                        self.package_name,
                        rebuild_err
                    );
                }
                InvokeOutcome::Completed(Box::new(Err(ExtensionError::Extism(error))))
            }
            PluginFailureKind::Trapped => {
                tracing::error!(
                    "Extension {} trapped (exit_code={}, attempt={}): {:?}",
                    self.package_name,
                    exit_code,
                    attempt,
                    error
                );
                self.record_trap_failure(state);
                if attempt == 0 && !cancelled.load(Ordering::SeqCst) {
                    if let Err(rebuild_err) = self.rebuild_plugin(state) {
                        return InvokeOutcome::Completed(Box::new(Err(rebuild_err)));
                    }
                    return InvokeOutcome::RetryAfterTrap;
                }
                InvokeOutcome::Completed(Box::new(Err(ExtensionError::Extism(error))))
            }
            PluginFailureKind::ApplicationError => {
                tracing::debug!(
                    "Extension {} returned application error (exit_code={}): {:?}",
                    self.package_name,
                    exit_code,
                    error
                );
                InvokeOutcome::Completed(Box::new(Err(ExtensionError::Extism(error))))
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn invoke_once(
        &self,
        command: &ExtensionCommand,
        cancelled: &AtomicBool,
        executing: &AtomicBool,
        attempt: u8,
    ) -> InvokeOutcome {
        let mut state = lock_plugin_state(&self.state, &self.package_name);
        if cancelled.load(Ordering::SeqCst) {
            return InvokeOutcome::Completed(Box::new(Err(ExtensionError::Extism(
                ExtismError::msg("cancelled"),
            ))));
        }

        if state.plugin.is_none()
            && let Err(rebuild_err) = self.rebuild_plugin(&mut state)
        {
            return InvokeOutcome::Completed(Box::new(Err(rebuild_err)));
        }

        let Some(managed) = state.plugin.as_mut() else {
            return InvokeOutcome::Completed(Box::new(Err(ExtensionError::NoContext)));
        };

        let Some(exec_guard) = ExecutingCallGuard::enter(&self.cancel_handle, cancelled, executing)
        else {
            return InvokeOutcome::Completed(Box::new(Err(ExtensionError::Extism(
                ExtismError::msg("cancelled"),
            ))));
        };

        tracing::debug!("Calling {:?} on {:?}", command, managed.plugin.id);
        let call_res = managed
            .plugin
            .call_get_error_code::<_, Prost<ExtensionCommandResponse>>(
                HANDLE_EXTENSION_COMMAND,
                Prost(command.clone()),
            );
        drop(exec_guard);

        match call_res {
            Ok(response) => {
                tracing::trace!("Finished calling on {:?}", managed.plugin.id);
                tracing::trace!("Response: {:?}", response);
                state.consecutive_trap_recoveries = 0;
                state.cooldown_until = None;
                let parsed_resp = response.0.sanitize(&self.package_name);
                InvokeOutcome::Completed(Box::new(Ok(parsed_resp)))
            }
            Err((error, exit_code)) => {
                self.handle_call_error(&mut state, error, exit_code, cancelled, attempt)
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn execute_with_recovery(
        &self,
        command: ExtensionCommand,
        cancelled: &AtomicBool,
        executing: &AtomicBool,
    ) -> Result<ExtensionCommandResponse, ExtensionError> {
        match self.invoke_once(&command, cancelled, executing, 0) {
            InvokeOutcome::Completed(result) => *result,
            InvokeOutcome::RetryAfterTrap => {
                match self.invoke_once(&command, cancelled, executing, 1) {
                    InvokeOutcome::Completed(result) => *result,
                    InvokeOutcome::RetryAfterTrap => Err(ExtensionError::PluginTrapped {
                        package_name: self.package_name.clone(),
                        reason: "extension trapped again on retry".to_string(),
                    }),
                }
            }
        }
    }
}

impl ExtismContext {
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn get_allowed_paths(
        permissions: &ManifestPermissions,
        ext_cache_dir: &Path,
        ext_dir: Option<&Path>,
        ext_data_dir: Option<&Path>,
    ) -> HashMap<String, PathBuf> {
        let mut allowed_paths = HashMap::new();

        for p in &permissions.paths {
            let key = &p.source;
            let value = &p.target;
            let parsed = resolve_path_vars(key.as_str(), ext_cache_dir, ext_dir, ext_data_dir);

            let Ok(parsed_path) = PathBuf::from_str(&parsed);
            let is_managed_dir = parsed_path.starts_with(ext_cache_dir)
                || ext_data_dir.is_some_and(|dir| parsed_path.starts_with(dir));
            if !parsed_path.exists()
                && is_managed_dir
                && let Err(e) = std::fs::create_dir_all(&parsed_path)
            {
                tracing::warn!("Failed to create extension path {:?}: {}", parsed_path, e);
            }
            if parsed_path.exists() {
                let Ok(value_path) = PathBuf::from_str(value);
                allowed_paths.insert(parsed, value_path);
            } else {
                tracing::warn!("Path {:?} does not exist", parsed_path);
            }
        }

        tracing::info!("Got allowed paths {:?}", allowed_paths);
        allowed_paths
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn ensure_wasmtime_config(cache_path: &Path) -> PathBuf {
        let config_path = cache_path.join("wasmtime").join("config.toml");
        static WRITTEN_PATHS: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();
        let mutex = WRITTEN_PATHS.get_or_init(|| Mutex::new(HashSet::new()));
        let mut paths = mutex.lock().unwrap();
        if !paths.contains(&config_path) || !config_path.exists() {
            let wasmtime_dir = config_path.parent().unwrap();
            if let Err(err) = fs::create_dir_all(wasmtime_dir.join("cache")) {
                tracing::error!(
                    "Failed to create wasmtime cache directory {:?}: {:?}",
                    wasmtime_dir.join("cache"),
                    err
                );
            }
            let config_contents = format!(
                r#"[cache]
directory = "{}"
cleanup-interval = "30m"
files-total-size-soft-limit = "1Gi"
"#,
                wasmtime_dir.join("cache").to_string_lossy()
            );
            // instrument: ignore
            if let Err(err) = fs::write(&config_path, config_contents) {
                tracing::error!(
                    "Failed to write wasmtime config {:?}: {:?}",
                    config_path,
                    err
                );
            }
            paths.insert(config_path.clone());
        }
        config_path
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn compile_and_instantiate(
        cache_path: &Path,
        plugin_manifest: Manifest,
        user_data: UserData<MainCommandUserData>,
    ) -> Result<(Arc<CompiledPlugin>, Plugin), ExtensionError> {
        let config_path = Self::ensure_wasmtime_config(cache_path);
        let span = Span::current();
        let handle = thread::Builder::new()
            .name("extism-init".to_string())
            .spawn(
                move || -> Result<(Arc<CompiledPlugin>, Plugin), ExtensionError> {
                    let _entered = span.enter();
                    let compile_slot = CompileSlotGuard::acquire();
                    let plugin_builder = PluginBuilder::new(plugin_manifest)
                        .with_wasi(true)
                        .with_http_response_headers(true)
                        .with_cache_config(config_path)
                        .with_function(
                            "send_main_command",
                            [PTR],
                            [PTR],
                            user_data,
                            send_main_command,
                        );

                    #[cfg(target_os = "ios")]
                    let plugin_builder =
                        plugin_builder.with_wasmtime_config(interpreter_config()?);

                    let compile_result = CompiledPlugin::new(plugin_builder);
                    drop(compile_slot);

                    let compiled = Arc::new(compile_result?);
                    let plugin = Plugin::new_from_compiled(&compiled)?;

                    Ok((compiled, plugin))
                },
            )
            .map_err(ExtensionError::Io)?;

        match handle.join() {
            Ok(result) => result,
            Err(payload) => {
                let message = panic_payload_message(payload);
                tracing::error!(
                    "Panic while compiling or instantiating extension plugin: {}",
                    message
                );
                Err(ExtensionError::Extism(ExtismError::msg(format!(
                    "Plugin initialization panicked: {}",
                    message
                ))))
            }
        }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn recovery_context(&self) -> RecoveryContext {
        RecoveryContext {
            compiled: Arc::clone(&self.compiled),
            state: Arc::clone(&self.state),
            cancel_handle: Arc::clone(&self.cancel_handle),
            package_name: self.package_name.clone(),
            process_manager: Arc::clone(&self.process_manager),
            socket_manager: Arc::clone(&self.socket_manager),
            ws_manager: Arc::clone(&self.ws_manager),
        }
    }
}

struct CancelGuard {
    cancel_handle: Arc<Mutex<CancelHandle>>,
    cancelled: Arc<AtomicBool>,
    executing: Arc<AtomicBool>,
    active: bool,
}

impl CancelGuard {
    #[tracing::instrument(level = "trace", skip_all)]
    fn new(
        cancel_handle: Arc<Mutex<CancelHandle>>,
        cancelled: Arc<AtomicBool>,
        executing: Arc<AtomicBool>,
    ) -> Self {
        Self {
            cancel_handle,
            cancelled,
            executing,
            active: true,
        }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn defuse(&mut self) { self.active = false; }
}

impl Drop for CancelGuard {
    fn drop(&mut self) {
        if self.active {
            let handle = lock_cancel_handle(&self.cancel_handle);
            self.cancelled.store(true, Ordering::SeqCst);
            if self.executing.load(Ordering::SeqCst)
                && let Err(error) = handle.cancel()
            {
                tracing::error!("Failed to send Extism cancel event: {:?}", error);
            }
        }
    }
}

#[async_trait::async_trait]
impl ExtensionContext for ExtismContext {
    #[tracing::instrument(level = "debug", skip_all)]
    async fn execute_command(
        &self,
        command: ExtensionCommand,
    ) -> Result<ExtensionCommandResponse, ExtensionError> {
        let cancelled = Arc::new(AtomicBool::new(false));
        let executing = Arc::new(AtomicBool::new(false));
        let mut guard = CancelGuard::new(
            Arc::clone(&self.cancel_handle),
            Arc::clone(&cancelled),
            Arc::clone(&executing),
        );

        let recovery = self.recovery_context();
        let (sender, receiver) = oneshot::channel();

        thread::spawn(move || {
            let result = recovery.execute_with_recovery(command, &cancelled, &executing);
            let _ = sender.send(result);
        });

        let result = match receiver.await {
            Ok(res) => res,
            Err(error) => Err(ExtensionError::Extism(ExtismError::msg(error.to_string()))),
        };

        guard.defuse();
        result
    }
}
