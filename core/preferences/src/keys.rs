use std::sync::LazyLock;

use preferences_proto::moosync::types::{
    PreferenceItem, PreferenceOption, PreferenceType, PreferenceValue, StatusDot, StringList,
    preference_value,
};

pub const DEFAULT_ARTIST_SPLITTER: &str = r",|;|&|\s+/\s+|(?i)\b(?:feat|ft)\.?";
pub const DEFAULT_MIN_SONG_DURATION_SECS: i32 = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NormalizationLevel {
    Quiet,
    Normal,
    Loud,
}

impl NormalizationLevel {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn from_key(key: &str) -> Self {
        match key {
            "quiet" => Self::Quiet,
            "loud" => Self::Loud,
            _ => Self::Normal,
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn target_lufs(self) -> f32 {
        match self {
            Self::Quiet => -23.0,
            Self::Normal => -14.0,
            Self::Loud => -11.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompileTimeRange {
    pub min: i32,
    pub max: i32,
}

impl CompileTimeRange {
    // moosync::no_instrument(reason = "const fn evaluated at compile time")
    pub const fn new(min: i32, max: i32) -> Self {
        assert!(min <= max, "Preference range min must be <= max");
        Self { min, max }
    }

    // moosync::no_instrument(reason = "const fn evaluated at compile time")
    pub const fn check_default(self, default_val: f32) {
        assert!(
            default_val >= self.min as f32 && default_val <= self.max as f32,
            "Default value out of compile-time range"
        );
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn to_validation_rule(self) -> String { format!(">= {} && <= {}", self.min, self.max) }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreferencePlatform {
    All,
    Desktop,
    Mobile,
}

impl PreferencePlatform {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn is_supported(self) -> bool {
        match self {
            Self::All => true,
            Self::Desktop => !cfg!(any(target_os = "android", target_os = "ios")),
            Self::Mobile => cfg!(any(target_os = "android", target_os = "ios")),
        }
    }
}

pub trait FromPreferenceValue: Sized {
    fn extract(item: &PreferenceItem) -> Option<Self>;
}

pub trait PreferenceItemExt {
    fn value<T: FromPreferenceValue>(&self) -> Option<T>;
    fn platform(&self) -> PreferencePlatform;
    fn is_supported_on_current_platform(&self) -> bool { self.platform().is_supported() }
}

impl PreferenceItemExt for PreferenceItem {
    #[tracing::instrument(level = "debug", skip_all)]
    fn value<T: FromPreferenceValue>(&self) -> Option<T> {
        if self.value.is_some() && self.default.is_some() {
            tracing::warn!(
                "Multiple values found for preference {}, returning first",
                self.id
            );
        }
        T::extract(self)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn platform(&self) -> PreferencePlatform { preference_platform(&self.id) }
}

impl FromPreferenceValue for bool {
    #[tracing::instrument(level = "debug", skip_all)]
    fn extract(item: &PreferenceItem) -> Option<Self> {
        let extract_val = |pv: &PreferenceValue| match &pv.value {
            Some(preference_value::Value::BoolValue(b)) => Some(*b),
            _ => None,
        };
        item.value
            .as_ref()
            .and_then(extract_val)
            .or_else(|| item.default.as_ref().and_then(extract_val))
    }
}

impl FromPreferenceValue for String {
    #[tracing::instrument(level = "debug", skip_all)]
    fn extract(item: &PreferenceItem) -> Option<Self> {
        let extract_val = |pv: &PreferenceValue| match &pv.value {
            Some(preference_value::Value::StringValue(s)) => Some(s.clone()),
            _ => None,
        };
        item.value
            .as_ref()
            .and_then(extract_val)
            .or_else(|| item.default.as_ref().and_then(extract_val))
    }
}

impl FromPreferenceValue for f32 {
    #[tracing::instrument(level = "debug", skip_all)]
    fn extract(item: &PreferenceItem) -> Option<Self> {
        let extract_val = |pv: &PreferenceValue| match &pv.value {
            Some(preference_value::Value::NumberValue(n)) => Some(*n),
            _ => None,
        };
        item.value
            .as_ref()
            .and_then(extract_val)
            .or_else(|| item.default.as_ref().and_then(extract_val))
    }
}

impl FromPreferenceValue for i32 {
    #[tracing::instrument(level = "debug", skip_all)]
    fn extract(item: &PreferenceItem) -> Option<Self> {
        let extract_val = |pv: &PreferenceValue| match &pv.value {
            Some(preference_value::Value::NumberValue(n)) => Some(*n as i32),
            _ => None,
        };
        item.value
            .as_ref()
            .and_then(extract_val)
            .or_else(|| item.default.as_ref().and_then(extract_val))
    }
}

impl FromPreferenceValue for u32 {
    #[tracing::instrument(level = "debug", skip_all)]
    fn extract(item: &PreferenceItem) -> Option<Self> {
        let extract_val = |pv: &PreferenceValue| match &pv.value {
            Some(preference_value::Value::NumberValue(n)) => Some(*n as u32),
            _ => None,
        };
        item.value
            .as_ref()
            .and_then(extract_val)
            .or_else(|| item.default.as_ref().and_then(extract_val))
    }
}

impl FromPreferenceValue for usize {
    #[tracing::instrument(level = "debug", skip_all)]
    fn extract(item: &PreferenceItem) -> Option<Self> {
        let extract_val = |pv: &PreferenceValue| match &pv.value {
            Some(preference_value::Value::NumberValue(n)) => Some(*n as usize),
            _ => None,
        };
        item.value
            .as_ref()
            .and_then(extract_val)
            .or_else(|| item.default.as_ref().and_then(extract_val))
    }
}

impl FromPreferenceValue for Vec<String> {
    #[tracing::instrument(level = "debug", skip_all)]
    fn extract(item: &PreferenceItem) -> Option<Self> {
        let extract_val = |pv: &PreferenceValue| match &pv.value {
            Some(preference_value::Value::ListValue(l)) => Some(l.values.clone()),
            _ => None,
        };
        item.value
            .as_ref()
            .and_then(extract_val)
            .or_else(|| item.default.as_ref().and_then(extract_val))
    }
}

impl FromPreferenceValue for Vec<StatusDot> {
    #[tracing::instrument(level = "debug", skip_all)]
    fn extract(item: &PreferenceItem) -> Option<Self> {
        let extract_val = |pv: &PreferenceValue| match &pv.value {
            Some(preference_value::Value::StatusList(l)) => Some(l.values.clone()),
            _ => None,
        };
        item.value
            .as_ref()
            .and_then(extract_val)
            .or_else(|| item.default.as_ref().and_then(extract_val))
    }
}

pub struct PreferenceKeySpec {
    pub item: &'static LazyLock<PreferenceItem>,
    pub internal: bool,
}

macro_rules! define_preferences {
    (@internal $val:expr) => { $val };
    (@internal) => { false };
    ($(
        $NAME:ident = $key:literal => {
            type: $pref_type:ident,
            title: $title:literal,
            subtitle: $subtitle:literal
            $(, placeholder: $placeholder:literal)?
            $(, validation: $validation:expr)?
            $(, default_string: $default_string:literal)?
            $(, default_bool: $default_bool:expr)?
            $(, default_number: $default_number:literal)?
            $(, default_list: [$($default_item:literal),* $(,)?])?
            $(, options: [$(($opt_id:literal, $opt_label:literal)),* $(,)?])?
            $(, platform: $platform:ident)?
            $(, internal: $internal:expr)?
            $(,)?
        };
    )*) => {
        #[tracing::instrument(level = "debug", skip_all)]
        pub fn preference_platform(id: &str) -> PreferencePlatform {
            match id {
                $(
                    $key => {
                        #[allow(unused_mut, unused_assignments)]
                        let mut platform = PreferencePlatform::All;
                        $(platform = PreferencePlatform::$platform;)?
                        platform
                    }
                )*
                _ => PreferencePlatform::All,
            }
        }

        pub const ALL_PREFERENCES: &[PreferenceKeySpec] = &[
            $(
                PreferenceKeySpec {
                    item: &$NAME,
                    internal: define_preferences!(@internal $($internal)?),
                },
            )*
        ];

        #[tracing::instrument(level = "debug", skip_all)]
        pub fn find_preference_key(id: &str) -> Option<&'static PreferenceKeySpec> {
            match id {
                $(
                    $key => {
                        const SPEC: PreferenceKeySpec = PreferenceKeySpec {
                            item: &$NAME,
                            internal: define_preferences!(@internal $($internal)?),
                        };
                        Some(&SPEC)
                    }
                )*
                _ => None,
            }
        }

        $(
            pub static $NAME: LazyLock<PreferenceItem> = LazyLock::new(|| {
                #[allow(unused_mut, unused_assignments)]
                let mut placeholder: Option<String> = None;
                $(
                    placeholder = Some($placeholder.to_string());
                )?

                #[allow(unused_mut, unused_assignments)]
                let mut validation: String = String::new();
                $(
                    validation = $validation.to_string();
                )?

                #[allow(unused_mut, unused_assignments)]
                let mut default: Option<PreferenceValue> = None;
                $(
                    default = Some(PreferenceValue {
                        value: Some(preference_value::Value::StringValue($default_string.to_string())),
                    });
                )?
                $(
                    default = Some(PreferenceValue {
                        value: Some(preference_value::Value::BoolValue($default_bool)),
                    });
                )?
                $(
                    default = Some(PreferenceValue {
                        value: Some(preference_value::Value::NumberValue($default_number as f32)),
                    });
                )?
                $(
                    default = Some(PreferenceValue {
                        value: Some(preference_value::Value::ListValue(StringList {
                            values: vec![$($default_item.to_string()),*],
                        })),
                    });
                )?

                #[allow(unused_mut, unused_assignments)]
                let mut options: Vec<PreferenceOption> = Vec::new();
                $(
                    options = vec![
                        $(
                            PreferenceOption {
                                id: $opt_id.to_string(),
                                label: $opt_label.to_string(),
                            },
                        )*
                    ];
                )?

                PreferenceItem {
                    id: $key.to_string(),
                    pref_type: PreferenceType::$pref_type as i32,
                    title: $title.to_string(),
                    subtitle: $subtitle.to_string(),
                    placeholder,
                    validation,
                    options,
                    value: None,
                    default,
                }
            });
        )*
    };
}

define_preferences! {
    MUSIC_PATHS = "music_paths" => {
        type: PathSelector,
        title: "Music Paths",
        subtitle: "Directories to scan for local audio files",
    };
    EXCLUDE_MUSIC_PATHS = "exclude_music_paths" => {
        type: PathSelector,
        title: "Exclude Music Paths",
        subtitle: "Directories to exclude from scanning",
    };
    SCAN_THREADS = "scan_threads" => {
        type: NumberInputGroup,
        title: "Scan Threads",
        subtitle: "Number of parallel worker threads used when scanning local directories",
        validation: ">= 0 && <= 128",
    };
    ARTIST_SPLITTER = "artist_splitter" => {
        type: TextInputGroup,
        title: "Artist Splitter",
        subtitle: "Regex pattern or characters used to separate multiple artists in track tags",
        placeholder: ",|;|&|\\s+/\\s+|(?i)\\b(?:feat|ft)\\.?",
    };
    SCAN_INTERVAL = "scan_interval" => {
        type: NumberInputGroup,
        title: "Scan Interval",
        subtitle: "Interval in seconds between automatic library scans (0 to disable)",
        validation: ">= 0",
    };
    MIN_SONG_DURATION = "min_song_duration" => {
        type: NumberInputGroup,
        title: "Minimum Song Duration (s)",
        subtitle: "Skip local audio files shorter than this duration in seconds (0 to scan all)",
        validation: ">= 0",
        default_number: 30.0,
    };
    THUMBNAIL_PATH = "thumbnail_path" => {
        type: SingleFileInput,
        title: "Thumbnail Path",
        subtitle: "Custom path to store generated thumbnails and album art cache",
    };
    ARTWORK_PATH = "artwork_path" => {
        type: SingleFileInput,
        title: "Artwork Path",
        subtitle: "Custom path to store fetched artist and playlist artwork",
    };
    AUTO_STARTUP = "auto_startup" => {
        type: ToggleGroup,
        title: "Auto Startup",
        subtitle: "Launch Moosync automatically when logging into the system",
        platform: Desktop,
    };
    MINIMIZE_TO_TRAY = "minimize_to_tray" => {
        type: ToggleGroup,
        title: "Minimize to Tray",
        subtitle: "Keep Moosync running in the system tray when closing the window",
        platform: Desktop,
    };
    JUKEBOX_MODE = "jukebox_mode" => {
        type: ToggleGroup,
        title: "Jukebox Mode",
        subtitle: "Prevent users from modifying the playback queue or stopping playback",
        platform: Desktop,
    };
    CLEAR_QUEUE = "clear_queue" => {
        type: ToggleGroup,
        title: "Clear Queue on Exit",
        subtitle: "Automatically clear the playback queue when closing the application",
    };
    PERSIST_PLAYBACK_STATE = "persist_playback_state" => {
        type: ToggleGroup,
        title: "Persist Playback State",
        subtitle: "Resume playing on startup if music was playing when the app closed",
    };
    DISABLE_AUTOPLAY = "disable_autoplay" => {
        type: ToggleGroup,
        title: "Disable Auto-play Queue",
        subtitle: "Do not automatically fetch or play recommended songs from extensions",
    };
    AUTOPLAY_WEIGHT = "autoplay_weight" => {
        type: NumberInputGroup,
        title: "Auto-play Queue Weight (%)",
        subtitle: "Probability (0-100%) of playing an auto-play song before your queue finishes",
        validation: ">= 0 && <= 100",
        default_number: 50.0,
    };
    VOLUME_PERSIST_MODE = "volume_persist_mode" => {
        type: RadioGroup,
        title: "Volume Persistence",
        subtitle: "How player volume levels are preserved between sessions",
        options: [
            ("no_persist", "Do not persist volume"),
            ("persist_separate", "Persist separate volume per output device"),
            ("persist_clamp", "Persist volume and clamp on restart"),
        ],
        platform: Desktop,
    };
    I18N_LANGUAGE = "i18n_language" => {
        type: DropdownGroup,
        title: "Language",
        subtitle: "Application display language",
        default_string: "en_US",
        options: [
            ("af_ZA", "Afrikaans"),
            ("ar_SA", "العربية"),
            ("ca_ES", "Català"),
            ("cs_CZ", "Čeština"),
            ("da_DK", "Dansk"),
            ("de_DE", "Deutsch"),
            ("el_GR", "Ελληνικά"),
            ("en_US", "English"),
            ("es_ES", "Español"),
            ("fi_FI", "Suomi"),
            ("fr_FR", "Français"),
            ("he_IL", "עברית"),
            ("hi_IN", "हिन्दी"),
            ("hu_HU", "Magyar"),
            ("it_IT", "Italiano"),
            ("ja_JP", "日本語"),
            ("ko_KR", "한국어"),
            ("nl_NL", "Nederlands"),
            ("no_NO", "Norsk"),
            ("pl_PL", "Polski"),
            ("pt_BR", "Português do Brasil"),
            ("pt_PT", "Português"),
            ("ro_RO", "Română"),
            ("ru_RU", "Русский"),
            ("sr_SP", "Srpski"),
            ("sv_SE", "Svenska"),
            ("tr_TR", "Türkçe"),
            ("uk_UA", "Українська"),
            ("vi_VN", "Tiếng Việt"),
            ("zh_CN", "简体中文"),
            ("zh_TW", "繁體中文"),
        ],
    };
    ACTIVE_THEME_ID = "active_theme_id" => {
        type: TextInputGroup,
        title: "Active Theme",
        subtitle: "Selected theme ID",
        default_string: "current",
    };
    EXTENSION_REGISTRIES = "extension_registries" => {
        type: TextArrayInput,
        title: "Extension Registries",
        subtitle: "Add or remove extension registry URLs (manifest.json)",
        placeholder: "https://example.com/manifest.json",
        validation: "^https?://.+",
        default_list: ["https://github.com/Moosync/moosync-exts/releases/latest/download/manifest.pb"],
        internal: true,
    };
    THEME_REGISTRIES = "theme_registries" => {
        type: TextArrayInput,
        title: "Theme Registries",
        subtitle: "Add or remove theme registry URLs (manifest.pb)",
        placeholder: "https://example.com/manifest.pb",
        validation: "^https?://.+",
    };
    CUSTOM_TITLEBAR = "custom_titlebar" => {
        type: ToggleGroup,
        title: "Custom Titlebar",
        subtitle: "Use a custom window titlebar instead of the native system titlebar",
        default_bool: !cfg!(target_os = "macos"),
        platform: Desktop,
    };
    LOG_LEVEL = "log_level" => {
        type: DropdownGroup,
        title: "Global Log Level",
        subtitle: "Default tracing log level applied across the application",
        default_string: "info",
        options: [
            ("error", "Error"),
            ("warn", "Warn"),
            ("info", "Info"),
            ("debug", "Debug"),
            ("trace", "Trace"),
        ],
    };
    LOG_CUSTOM_FILTER = "log_custom_filter" => {
        type: TextInputGroup,
        title: "Custom Log Filter",
        subtitle: "Optional extra EnvFilter directives appended to global and component levels",
        placeholder: "e.g. hyper=warn,sqlx=info",
        default_string: "",
    };
    TRACY_PROFILING = "tracy_profiling" => {
        type: ToggleGroup,
        title: "Tracy Profiling",
        subtitle: "Emit Tracy profiling logs for external Tracy profiler connections",
        default_bool: false,
    };
    LOG_RECORDING_ENABLED = "log_recording_enabled" => {
        type: ToggleGroup,
        title: "Record Live Logs",
        subtitle: "Capture in-app logs in the background for the Settings Log Viewer",
        default_bool: false,
    };
    LOG_COMPONENT_SLINT_APP = "log_component_slint_app" => {
        type: DropdownGroup,
        title: "UI (Slint) Log Level",
        subtitle: "Override log level for the slint_app UI crate",
        default_string: "inherit",
        options: [
            ("inherit", "Inherit Global"),
            ("error", "Error"),
            ("warn", "Warn"),
            ("info", "Info"),
            ("debug", "Debug"),
            ("trace", "Trace"),
        ],
    };
    LOG_COMPONENT_STATE_MANAGER = "log_component_state_manager" => {
        type: DropdownGroup,
        title: "State Manager Log Level",
        subtitle: "Override log level for the state_manager crate",
        default_string: "inherit",
        options: [
            ("inherit", "Inherit Global"),
            ("error", "Error"),
            ("warn", "Warn"),
            ("info", "Info"),
            ("debug", "Debug"),
            ("trace", "Trace"),
        ],
    };
    LOG_COMPONENT_PLAYER = "log_component_player" => {
        type: DropdownGroup,
        title: "Audio Player Log Level",
        subtitle: "Override log level for the player crate",
        default_string: "inherit",
        options: [
            ("inherit", "Inherit Global"),
            ("error", "Error"),
            ("warn", "Warn"),
            ("info", "Info"),
            ("debug", "Debug"),
            ("trace", "Trace"),
        ],
    };
    LOG_COMPONENT_DATABASE = "log_component_database" => {
        type: DropdownGroup,
        title: "Database Log Level",
        subtitle: "Override log level for the database crate",
        default_string: "inherit",
        options: [
            ("inherit", "Inherit Global"),
            ("error", "Error"),
            ("warn", "Warn"),
            ("info", "Info"),
            ("debug", "Debug"),
            ("trace", "Trace"),
        ],
    };
    LOG_COMPONENT_EXTENSIONS = "log_component_extensions" => {
        type: DropdownGroup,
        title: "Extensions Log Level",
        subtitle: "Override log level for the extensions crate",
        default_string: "inherit",
        options: [
            ("inherit", "Inherit Global"),
            ("error", "Error"),
            ("warn", "Warn"),
            ("info", "Info"),
            ("debug", "Debug"),
            ("trace", "Trace"),
        ],
    };
    LOG_COMPONENT_FILE_SCANNER = "log_component_file_scanner" => {
        type: DropdownGroup,
        title: "File Scanner Log Level",
        subtitle: "Override log level for the file_scanner crate",
        default_string: "inherit",
        options: [
            ("inherit", "Inherit Global"),
            ("error", "Error"),
            ("warn", "Warn"),
            ("info", "Info"),
            ("debug", "Debug"),
            ("trace", "Trace"),
        ],
    };
    LOG_COMPONENT_CACHE = "log_component_cache" => {
        type: DropdownGroup,
        title: "Cache Log Level",
        subtitle: "Override log level for the cache crate",
        default_string: "inherit",
        options: [
            ("inherit", "Inherit Global"),
            ("error", "Error"),
            ("warn", "Warn"),
            ("info", "Info"),
            ("debug", "Debug"),
            ("trace", "Trace"),
        ],
    };
    LOG_COMPONENT_MPRIS = "log_component_mpris" => {
        type: DropdownGroup,
        title: "MPRIS Log Level",
        subtitle: "Override log level for the mpris crate",
        default_string: "inherit",
        options: [
            ("inherit", "Inherit Global"),
            ("error", "Error"),
            ("warn", "Warn"),
            ("info", "Info"),
            ("debug", "Debug"),
            ("trace", "Trace"),
        ],
    };
    LOG_COMPONENT_THEMES = "log_component_themes" => {
        type: DropdownGroup,
        title: "Themes Log Level",
        subtitle: "Override log level for the themes crate",
        default_string: "inherit",
        options: [
            ("inherit", "Inherit Global"),
            ("error", "Error"),
            ("warn", "Warn"),
            ("info", "Info"),
            ("debug", "Debug"),
            ("trace", "Trace"),
        ],
    };
    LOG_COMPONENT_PREFERENCES = "log_component_preferences" => {
        type: DropdownGroup,
        title: "Preferences Log Level",
        subtitle: "Override log level for the preferences crate",
        default_string: "inherit",
        options: [
            ("inherit", "Inherit Global"),
            ("error", "Error"),
            ("warn", "Warn"),
            ("info", "Info"),
            ("debug", "Debug"),
            ("trace", "Trace"),
        ],
    };
    LOG_COMPONENT_SPOTIFY_PLAYER = "log_component_spotify_player" => {
        type: DropdownGroup,
        title: "Spotify Player Log Level",
        subtitle: "Override log level for the spotify_player crate",
        default_string: "inherit",
        options: [
            ("inherit", "Inherit Global"),
            ("error", "Error"),
            ("warn", "Warn"),
            ("info", "Info"),
            ("debug", "Debug"),
            ("trace", "Trace"),
        ],
    };
    LOG_COMPONENT_OAUTH = "log_component_oauth" => {
        type: DropdownGroup,
        title: "OAuth Log Level",
        subtitle: "Override log level for the oauth crate",
        default_string: "inherit",
        options: [
            ("inherit", "Inherit Global"),
            ("error", "Error"),
            ("warn", "Warn"),
            ("info", "Info"),
            ("debug", "Debug"),
            ("trace", "Trace"),
        ],
    };
    LOG_COMPONENT_TYPES = "log_component_types" => {
        type: DropdownGroup,
        title: "Core Types Log Level",
        subtitle: "Override log level for the types crate",
        default_string: "inherit",
        options: [
            ("inherit", "Inherit Global"),
            ("error", "Error"),
            ("warn", "Warn"),
            ("info", "Info"),
            ("debug", "Debug"),
            ("trace", "Trace"),
        ],
    };
    LOG_COMPONENT_LOGGING = "log_component_logging" => {
        type: DropdownGroup,
        title: "Logging Log Level",
        subtitle: "Override log level for the logging crate",
        default_string: "inherit",
        options: [
            ("inherit", "Inherit Global"),
            ("error", "Error"),
            ("warn", "Warn"),
            ("info", "Info"),
            ("debug", "Debug"),
            ("trace", "Trace"),
        ],
    };
    DISABLE_AUDIO_CACHE = "disable_audio_cache" => {
        type: ToggleGroup,
        title: "Disable Remote Song Caching",
        subtitle: "Do not cache streamed remote song chunks to disk",
    };
    CACHE_MAX_SIZE_AUDIO_MB = "cache_max_size_audio_mb" => {
        type: NumberInputGroup,
        title: "Audio Cache Max Size (MiB)",
        subtitle: "Maximum disk space for cached remote songs (0 = unlimited)",
        validation: ">= 0",
        default_number: 10240.0,
    };
    CACHE_MAX_SIZE_IMAGE_MB = "cache_max_size_image_mb" => {
        type: NumberInputGroup,
        title: "Image Cache Max Size (MiB)",
        subtitle: "Maximum disk space for cached album art images (0 = unlimited)",
        validation: ">= 0",
        default_number: 1024.0,
    };
    CACHE_MAX_SIZE_BLURRED_COVER_MB = "cache_max_size_blurred_cover_mb" => {
        type: NumberInputGroup,
        title: "Blurred Cover Cache Max Size (MiB)",
        subtitle: "Maximum disk space for blurred cover art cache (0 = unlimited)",
        validation: ">= 0",
        default_number: 512.0,
    };
    CACHE_MAX_SIZE_THUMBNAILS_MB = "cache_max_size_thumbnails_mb" => {
        type: NumberInputGroup,
        title: "Thumbnails Cache Max Size (MiB)",
        subtitle: "Maximum disk space for generated thumbnails (0 = unlimited)",
        validation: ">= 0",
        default_number: 512.0,
    };
    CACHE_MAX_SIZE_WASMTIME_MB = "cache_max_size_wasmtime_mb" => {
        type: NumberInputGroup,
        title: "Wasmtime Cache Max Size (MiB)",
        subtitle: "Maximum disk space for compiled WASM extension cache (0 = unlimited)",
        validation: ">= 0",
        default_number: 512.0,
    };
    CACHE_MAX_SIZE_EXTENSION_DISK_MB = "cache_max_size_extension_disk_mb" => {
        type: NumberInputGroup,
        title: "Extension Disk Cache Max Size (MiB)",
        subtitle: "Maximum disk space for extension disk caches (0 = unlimited)",
        validation: ">= 0",
        default_number: 1024.0,
    };
    CACHE_MAX_SIZE_LOGS_MB = "cache_max_size_logs_mb" => {
        type: NumberInputGroup,
        title: "Logs Max Size (MiB)",
        subtitle: "Maximum disk space for retained log files (0 = unlimited)",
        validation: ">= 0",
        default_number: 256.0,
    };
    GAPLESS_PLAYBACK = "gapless_playback" => {
        type: ToggleGroup,
        title: "Gapless Playback",
        subtitle: "Eliminate silence between consecutive tracks by pre-buffering the next track",
        default_bool: true,
    };
    CROSSFADE_DURATION = "crossfade_duration" => {
        type: NumberInputGroup,
        title: "Crossfade Duration (ms)",
        subtitle: "Overlap and fade between tracks in milliseconds (0 to disable, max 15000 ms)",
        validation: &{
            const RANGE: CompileTimeRange = CompileTimeRange::new(0, 15000);
            const _: () = RANGE.check_default(0.0);
            RANGE.to_validation_rule()
        },
        default_number: 0.0,
    };
    VOLUME_NORMALIZATION = "volume_normalization" => {
        type: ToggleGroup,
        title: "Volume Normalization",
        subtitle: "Equalize perceived loudness across tracks using ReplayGain tags or real-time LUFS",
        default_bool: false,
    };
    NORMALIZATION_LEVEL = "normalization_level" => {
        type: DropdownGroup,
        title: "Normalization Level",
        subtitle: "Target loudness preset when volume normalization is enabled",
        default_string: "normal",
        options: [
            ("quiet", "Quiet"),
            ("normal", "Normal"),
            ("loud", "Loud"),
        ],
    };
    AUTO_CHECK_UPDATES = "auto_check_updates" => {
        type: ToggleGroup,
        title: "Check for Updates on Startup",
        subtitle: "Automatically check for new Moosync releases when the app starts",
        default_bool: true,
    };
    UPDATE_INCLUDE_PRERELEASES = "update_include_prereleases" => {
        type: ToggleGroup,
        title: "Include Pre-releases",
        subtitle: "Opt in to beta and pre-release Moosync versions",
        default_bool: false,
    };
    SKIPPED_UPDATE_VERSION = "skipped_update_version" => {
        type: TextInputGroup,
        title: "Skipped Update Version",
        subtitle: "Version skipped by the user",
        default_string: "",
    };
    RECOMMENDATION_ENGINE_MODE = "recommendation_engine_mode" => {
        type: DropdownGroup,
        title: "Recommendation Engine Mode",
        subtitle: "Option 1 uses Audio + Acoustic ML; Option 3 uses lightweight Metadata-Lite clustering",
        default_string: "audio_ml",
        options: [
            ("audio_ml", "Option 1 · Audio + Acoustic ML"),
            ("metadata_lite", "Option 3 · Metadata-Lite (Fast)"),
        ],
    };
    RECOMMENDATION_EXPLORATION_RATIO = "recommendation_exploration_ratio" => {
        type: NumberInputGroup,
        title: "Exploration Ratio (%)",
        subtitle: "Percentage of new/unheard tracks blended into recommendations (0 to 100)",
        validation: &{
            const RANGE: CompileTimeRange = CompileTimeRange::new(0, 100);
            const _: () = RANGE.check_default(45.0);
            RANGE.to_validation_rule()
        },
        default_number: 45.0,
    };
    RECOMMENDATION_VIBE = "recommendation_vibe" => {
        type: DropdownGroup,
        title: "Recommendation Vibe",
        subtitle: "Default energy profile used when generating Taste Mixes and autoplay",
        default_string: "auto",
        options: [
            ("auto", "Auto (Match Time of Day)"),
            ("upbeat", "Upbeat"),
            ("balanced", "Balanced"),
            ("lowkey", "Lowkey"),
            ("focus", "Focus"),
        ],
    };
    RECOMMENDATION_LANGUAGE_MODE = "recommendation_language_mode" => {
        type: DropdownGroup,
        title: "Recommendation Language Mode",
        subtitle: "Choose whether mixes match your dominant language or blend multiple languages",
        default_string: "auto",
        options: [
            ("auto", "Auto"),
            ("dominant", "Dominant Language"),
            ("mix", "Mix Languages"),
        ],
    };
    RECOMMENDATION_PREFERRED_LANGUAGES = "recommendation_preferred_languages" => {
        type: TextInputGroup,
        title: "Preferred Languages",
        subtitle: "Comma-separated language codes (e.g. en, hi, pa, es)",
        default_string: "",
    };
    RECOMMENDATION_PREFERRED_GENRES = "recommendation_preferred_genres" => {
        type: TextInputGroup,
        title: "Preferred Genres",
        subtitle: "Comma-separated genres used for cold-start recommendations",
        default_string: "",
    };
    RECOMMENDATION_ONLINE_DISCOVERY = "recommendation_online_discovery" => {
        type: ToggleGroup,
        title: "Online Discovery (ListenBrainz / AcousticBrainz)",
        subtitle: "Fetch open-source similar tracks and audio features on the fly",
        default_bool: true,
    };
    RECOMMENDATION_EXTENSION_PROVISIONED = "recommendation_extension_provisioned" => {
        type: ToggleGroup,
        title: "Recommendation Extension Provisioned",
        subtitle: "Whether the Taste Explorer extension was installed on this device before",
        default_bool: false,
        internal: true,
    };
    PLAYLIST_CACHE_EXTENSION_PROVISIONED = "playlist_cache_extension_provisioned" => {
        type: ToggleGroup,
        title: "Playlist Cache Extension Provisioned",
        subtitle: "Whether the Playlist Cache extension was installed on this device before",
        default_bool: false,
        internal: true,
    };
    WIDEVINE_CDM_PATH = "widevine_cdm_path" => {
        type: TextInputGroup,
        title: "Widevine CDM Library Path",
        subtitle: "Optional custom path to the Widevine CDM shared library",
        default_string: "",
    };
}

pub const LOG_COMPONENT_PREFS: &[(&str, &LazyLock<PreferenceItem>)] = &[
    ("slint_app", &LOG_COMPONENT_SLINT_APP),
    ("state_manager", &LOG_COMPONENT_STATE_MANAGER),
    ("player", &LOG_COMPONENT_PLAYER),
    ("database", &LOG_COMPONENT_DATABASE),
    ("extensions", &LOG_COMPONENT_EXTENSIONS),
    ("file_scanner", &LOG_COMPONENT_FILE_SCANNER),
    ("cache", &LOG_COMPONENT_CACHE),
    ("mpris", &LOG_COMPONENT_MPRIS),
    ("themes", &LOG_COMPONENT_THEMES),
    ("preferences", &LOG_COMPONENT_PREFERENCES),
    ("spotify_player", &LOG_COMPONENT_SPOTIFY_PLAYER),
    ("oauth", &LOG_COMPONENT_OAUTH),
    ("types", &LOG_COMPONENT_TYPES),
    ("logging", &LOG_COMPONENT_LOGGING),
];

#[derive(Debug, PartialEq)]
pub enum PreferenceKeyTarget<'a> {
    Builtin(&'static PreferenceItem),
    Extension {
        full_key: &'a str,
        package_name: &'a str,
        preference_key: &'a str,
    },
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn is_logging_key(key: &str) -> bool {
    key == LOG_LEVEL.id
        || key == LOG_CUSTOM_FILTER.id
        || key == TRACY_PROFILING.id
        || LOG_COMPONENT_PREFS
            .iter()
            .any(|(_, preference)| preference.id == key)
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn format_extension_preference_key(package_name: &str, preference_key: &str) -> String {
    format!("ext:{package_name}:{preference_key}")
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn parse_extension_preference_key(key: &str) -> Option<(&str, &str)> {
    let rest = key.strip_prefix("ext:")?;
    let (package_name, preference_key) = rest.split_once(':')?;
    if package_name.is_empty() || preference_key.is_empty() {
        return None;
    }
    Some((package_name, preference_key))
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn resolve_user_preference_key(key: &str) -> Result<PreferenceKeyTarget<'_>, String> {
    if let Some(specification) = find_preference_key(key) {
        if specification.internal {
            return Err(format!(
                "Preference '{key}' is internal and cannot be managed as a user setting"
            ));
        }
        return Ok(PreferenceKeyTarget::Builtin(specification.item));
    }
    if let Some((package_name, preference_key)) = parse_extension_preference_key(key) {
        return Ok(PreferenceKeyTarget::Extension {
            full_key: key,
            package_name,
            preference_key,
        });
    }
    Err(format!("Unknown preference key '{key}'"))
}
