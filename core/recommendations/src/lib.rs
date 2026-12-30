//! Client for the Taste Explorer extension, which generates recommendations,
//! Taste Mix playlists and smart playlists. This crate only gathers the user's
//! data and settings for it and saves what it creates.

pub mod backend;
mod covers;
mod library;
pub mod playlists;
pub mod service;
mod timezone;

pub use backend::{RecommendationBackend, RecommendationError, TASTE_EXPLORER_PACKAGE};
pub use playlists::{TASTE_MIX_PREFIX, is_taste_mix_playlist_id};
pub use service::{RecommendationService, SmartPlaylistInput, SmartPlaylistResult};

#[cfg(test)]
mod backend_test;
#[cfg(test)]
mod covers_test;
#[cfg(test)]
mod library_test;
#[cfg(test)]
mod playlists_test;
#[cfg(test)]
mod service_test;
#[cfg(test)]
mod timezone_test;
