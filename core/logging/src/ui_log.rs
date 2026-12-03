use std::{
    collections::VecDeque,
    fmt::Write as _,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::SystemTime,
};

use tracing::field::{Field, Visit};
use tracing_subscriber::{Layer, layer::Context};

pub const MAX_UI_LOG_ENTRIES: usize = 2000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LogLevel {
    Error,
    Warn,
    Info,
    Debug,
    Trace,
}

impl LogLevel {
    #[tracing::instrument(level = "trace", skip_all)]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Error => "ERROR",
            Self::Warn => "WARN",
            Self::Info => "INFO",
            Self::Debug => "DEBUG",
            Self::Trace => "TRACE",
        }
    }
}

impl From<&tracing::Level> for LogLevel {
    fn from(level: &tracing::Level) -> Self {
        match *level {
            tracing::Level::ERROR => Self::Error,
            tracing::Level::WARN => Self::Warn,
            tracing::Level::INFO => Self::Info,
            tracing::Level::DEBUG => Self::Debug,
            tracing::Level::TRACE => Self::Trace,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogEntry {
    pub id: u64,
    pub timestamp: SystemTime,
    pub level: LogLevel,
    pub origin: String,
    pub crate_name: &'static str,
    pub target: &'static str,
    pub source: String,
    pub span: &'static str,
    pub message: String,
}

struct MessageVisitor {
    message: String,
    extra_fields: String,
    extension_pkg: Option<String>,
}

impl MessageVisitor {
    // moosync::no_instrument(reason = "MessageVisitor runs inside
    // UiLogLayer::on_event")
    fn new() -> Self {
        Self {
            message: String::new(),
            extra_fields: String::new(),
            extension_pkg: None,
        }
    }

    // moosync::no_instrument(reason = "MessageVisitor runs inside
    // UiLogLayer::on_event")
    fn resolve_origin(&self, crate_name: &str, target: &str) -> String {
        if let Some(pkg) = &self.extension_pkg {
            return format!("Extension ({pkg})");
        }
        if crate_name == "extensions" || target.contains("extism") {
            return "Extension".to_string();
        }
        "App".to_string()
    }

    // moosync::no_instrument(reason = "MessageVisitor runs inside
    // UiLogLayer::on_event")
    fn into_message(self) -> String {
        if self.message.is_empty() {
            return self.extra_fields;
        }
        if self.extra_fields.is_empty() {
            return self.message;
        }
        format!("{} {}", self.message, self.extra_fields)
    }
}

impl Visit for MessageVisitor {
    // moosync::no_instrument(reason = "MessageVisitor runs inside
    // UiLogLayer::on_event")
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.message.push_str(value);
            return;
        }
        if matches!(field.name(), "package_name" | "plugin" | "extension")
            && self.extension_pkg.is_none()
        {
            self.extension_pkg = Some(value.to_string());
        }
        if !self.extra_fields.is_empty() {
            self.extra_fields.push(' ');
        }
        let _ = write!(self.extra_fields, "{}={}", field.name(), value);
    }

    // moosync::no_instrument(reason = "MessageVisitor runs inside
    // UiLogLayer::on_event")
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            let _ = write!(self.message, "{:?}", value);
            return;
        }
        if matches!(field.name(), "package_name" | "plugin" | "extension")
            && self.extension_pkg.is_none()
        {
            self.extension_pkg = Some(format!("{:?}", value).trim_matches('"').to_string());
        }
        if !self.extra_fields.is_empty() {
            self.extra_fields.push(' ');
        }
        let _ = write!(self.extra_fields, "{}={:?}", field.name(), value);
    }
}

pub struct UiLogLayer {
    buffer: Arc<Mutex<VecDeque<LogEntry>>>,
    next_id: AtomicU64,
}

impl UiLogLayer {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(buffer: Arc<Mutex<VecDeque<LogEntry>>>) -> Self {
        Self {
            buffer,
            next_id: AtomicU64::new(1),
        }
    }
}

impl<S> Layer<S> for UiLogLayer
where
    S: tracing::Subscriber + for<'lookup> tracing_subscriber::registry::LookupSpan<'lookup>,
{
    // moosync::no_instrument(reason = "UiLogLayer::on_event must not create
    // tracing spans while recording events")
    fn on_event(&self, event: &tracing::Event<'_>, ctx: Context<'_, S>) {
        let metadata = event.metadata();
        let target = metadata.target();
        let crate_name = target.split("::").next().unwrap_or(target);
        let source = match (metadata.file(), metadata.line()) {
            (Some(file), Some(line)) => format!("{file}:{line}"),
            (Some(file), None) => file.to_string(),
            _ => metadata.module_path().unwrap_or(target).to_string(),
        };
        let span = ctx
            .lookup_current()
            .map(|current| current.name())
            .unwrap_or("");

        let mut visitor = MessageVisitor::new();
        event.record(&mut visitor);
        let origin = visitor.resolve_origin(crate_name, target);
        let message = visitor.into_message();

        let entry = LogEntry {
            id: self.next_id.fetch_add(1, Ordering::Relaxed),
            timestamp: SystemTime::now(),
            level: LogLevel::from(metadata.level()),
            origin,
            crate_name,
            target,
            source,
            span,
            message,
        };

        if let Ok(mut guard) = self.buffer.try_lock() {
            if guard.len() >= MAX_UI_LOG_ENTRIES {
                guard.pop_front();
            }
            guard.push_back(entry);
        }
    }
}
