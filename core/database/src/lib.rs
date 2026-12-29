pub mod analytics;
mod analytics_aggregation;
#[cfg(test)]
mod analytics_aggregation_test;
mod analytics_query;
#[cfg(test)]
mod analytics_query_test;
pub mod cache;
#[cfg(test)]
mod cache_test;
pub mod database;
#[cfg(test)]
mod database_test;
pub mod entities;
pub mod error;
#[cfg(test)]
mod lib_test_smoke;
pub mod migrations;
#[cfg(test)]
mod migrations_test;
pub mod models;
pub mod playlists;
pub mod pool;
pub mod search;
pub mod songs;
pub mod utils;
#[cfg(test)]
mod utils_test;

pub use analytics::{
    PagedArtistAnalytics, PagedGenreAnalytics, PagedListeningHistory, PagedSongAnalytics,
    PlaybackSessionRecord,
};
pub use database::{Database, DatabaseInterceptor, InterceptedDatabase};
