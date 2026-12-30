//! Pure-Rust machine learning recommendation engine for Taste Explorer.
//!
//! This folder has zero Moosync UI or networking calls inside it. That keeps
//! the math easy to read for beginners and fast to unit-test natively.
//!
//! The pipeline runs in five simple steps:
//! 1. `config`    - Read user preferences (Option 1 Audio ML vs Option 3 Lite).
//! 2. `context`   - Detect time of day, day of week, vibe, and language.
//! 3. `features`  - Turn each song into a list of numbers (an embedding
//!    vector).
//! 4. `profiles`  - Group listening history into separate taste profiles.
//! 5. `clustering` & `ranker` - Blend profiles, cluster songs with K-Means++,
//!    and pick a diverse discovery queue using Maximal Marginal Relevance
//!    (MMR).
//! 6. `discovery` - Build URLs and parse JSON for ListenBrainz, MusicBrainz,
//!    and AcousticBrainz without doing any network I/O here.

pub mod clustering;
#[cfg(test)]
mod clustering_test;
pub mod config;
#[cfg(test)]
mod config_test;
pub mod context;
#[cfg(test)]
mod context_test;
pub mod discovery;
#[cfg(test)]
mod discovery_test;
pub mod features;
#[cfg(test)]
mod features_test;
pub mod profiles;
#[cfg(test)]
mod profiles_test;
pub mod ranker;
#[cfg(test)]
mod ranker_test;

#[cfg(target_arch = "wasm32")]
pub(crate) use moosync_edk::serde_json;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use serde_json;
