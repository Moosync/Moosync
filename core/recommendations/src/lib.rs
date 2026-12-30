pub use taste_explorer_engine as engine;

pub mod online;
pub mod playlists;
pub mod service;

pub use playlists::{TASTE_MIX_PREFIX, is_taste_mix_playlist_id};
pub use service::{RecommendationService, SmartPlaylistInput, SmartPlaylistResult};

#[cfg(test)]
mod service_test;
