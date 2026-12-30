//! Decides, from the two devices' change manifests, what has to move where.
//!
//! Each manifest only lists entities changed since the last successful sync
//! between the two devices, so:
//! - changed on one side only: that side's version is copied over,
//! - changed on both sides with identical content: nothing to do,
//! - changed on both sides, differently: the newer change wins, unless both
//!   changes happened within the conflict window, in which case the user picks,
//! - playlists that existed before LAN sync was set up on both devices have no
//!   known age; those are merged (union of songs) instead of overwritten.

use std::{
    collections::{BTreeMap, BTreeSet},
    mem,
};

use crate::protocol::{EntityKey, EntityKind, ManifestEntry};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    pub local: ManifestEntry,
    pub remote: ManifestEntry,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictChoice {
    KeepLocal,
    KeepRemote,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct MergePlan {
    pub pull: BTreeSet<EntityKey>,
    pub push: BTreeSet<EntityKey>,
    pub union: BTreeSet<EntityKey>,
    pub conflicts: Vec<Conflict>,
}

impl MergePlan {
    #[tracing::instrument(level = "trace", skip_all)]
    pub fn total_items(&self) -> u64 {
        (self.pull.len() + self.push.len() + self.union.len() * 2 + self.conflicts.len()) as u64
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub fn is_empty(&self) -> bool {
        self.pull.is_empty()
            && self.push.is_empty()
            && self.union.is_empty()
            && self.conflicts.is_empty()
    }

    /// Applies the user's answers. `choices` is parallel to `conflicts`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn resolve(&mut self, choices: &[ConflictChoice]) {
        let conflicts = mem::take(&mut self.conflicts);
        for (conflict, choice) in conflicts.into_iter().zip(choices.iter()) {
            match choice {
                ConflictChoice::KeepLocal => self.push.insert(conflict.local.key),
                ConflictChoice::KeepRemote => self.pull.insert(conflict.remote.key),
            };
        }
    }

    /// Fallback when nobody can be asked: the newer change wins, and on an
    /// exact tie this device's version is kept (and pushed, so both converge).
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn resolve_newest(&mut self) {
        let choices: Vec<ConflictChoice> = self
            .conflicts
            .iter()
            .map(|conflict| newest_choice(&conflict.local, &conflict.remote))
            .collect();
        self.resolve(&choices);
    }
}

#[tracing::instrument(level = "trace", skip_all)]
fn newest_choice(local: &ManifestEntry, remote: &ManifestEntry) -> ConflictChoice {
    if remote.updated_at > local.updated_at {
        ConflictChoice::KeepRemote
    } else {
        ConflictChoice::KeepLocal
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Decision {
    Nothing,
    Pull,
    Push,
    Union,
    Ask,
}

#[tracing::instrument(level = "trace", skip_all)]
fn same_content(local: &ManifestEntry, remote: &ManifestEntry) -> bool {
    local.deleted == remote.deleted && (local.deleted || local.hash == remote.hash)
}

#[tracing::instrument(level = "trace", skip_all)]
fn is_unknown_age_playlist(entry: &ManifestEntry) -> bool {
    entry.key.kind == EntityKind::Playlist && entry.updated_at == 0 && !entry.deleted
}

#[tracing::instrument(level = "trace", skip_all)]
fn decide(local: &ManifestEntry, remote: &ManifestEntry, window_ms: i64) -> Decision {
    if same_content(local, remote) {
        return Decision::Nothing;
    }
    if is_unknown_age_playlist(local) && is_unknown_age_playlist(remote) {
        return Decision::Union;
    }
    if (local.updated_at - remote.updated_at).abs() <= window_ms {
        return Decision::Ask;
    }
    if remote.updated_at > local.updated_at {
        Decision::Pull
    } else {
        Decision::Push
    }
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn plan(local: &[ManifestEntry], remote: &[ManifestEntry], window_ms: i64) -> MergePlan {
    let local_by_key: BTreeMap<&EntityKey, &ManifestEntry> =
        local.iter().map(|entry| (&entry.key, entry)).collect();
    let remote_by_key: BTreeMap<&EntityKey, &ManifestEntry> =
        remote.iter().map(|entry| (&entry.key, entry)).collect();
    let mut result = MergePlan::default();

    for (key, remote_entry) in &remote_by_key {
        let decision = match local_by_key.get(key) {
            Some(local_entry) => decide(local_entry, remote_entry, window_ms),
            None => Decision::Pull,
        };
        match decision {
            Decision::Nothing => {}
            Decision::Pull => {
                result.pull.insert((*key).clone());
            }
            Decision::Push => {
                result.push.insert((*key).clone());
            }
            Decision::Union => {
                result.union.insert((*key).clone());
            }
            Decision::Ask => {
                if let Some(local_entry) = local_by_key.get(key) {
                    result.conflicts.push(Conflict {
                        local: (*local_entry).clone(),
                        remote: (*remote_entry).clone(),
                    });
                }
            }
        }
    }

    for key in local_by_key.keys() {
        if !remote_by_key.contains_key(key) {
            result.push.insert((*key).clone());
        }
    }
    result
}
