pub(crate) mod config;
#[cfg(test)]
mod config_test;
pub(crate) mod fetcher;
#[cfg(test)]
mod fetcher_test;
pub(crate) mod reader;
#[cfg(test)]
mod reader_test;
pub(crate) mod session;
#[cfg(test)]
mod session_test;

use std::io::Error as IoError;

use thiserror::Error;

/// Errors produced while parsing, negotiating, or streaming a YouTube SABR
/// audio track.
#[derive(Error, Debug, PartialEq, Eq)]
pub enum SabrError {
    #[error("Invalid SABR URL: {0}")]
    InvalidUrl(String),
    #[error("Missing SABR query parameter: {0}")]
    MissingParameter(&'static str),
    #[error("Invalid SABR query parameter '{name}': {reason}")]
    InvalidParameter { name: &'static str, reason: String },
    #[error("SABR protocol error: {0}")]
    Protocol(String),
    #[error("SABR HTTP error: {0}")]
    Http(String),
    #[error("SABR stream attestation was rejected")]
    StreamRejected,
    #[error("SABR stream requires reloading player response")]
    ReloadRequired,
    #[error("SABR server error (kind={kind:?}, code={code:?})")]
    ServerError {
        kind: Option<String>,
        code: Option<i32>,
    },
    #[error("SABR stream stalled with no media progress")]
    Stalled,
}

impl From<SabrError> for IoError {
    #[tracing::instrument(level = "debug", skip_all)]
    fn from(error: SabrError) -> Self { IoError::other(error.to_string()) }
}
