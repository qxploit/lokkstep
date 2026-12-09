//! In-process cache of each user's grants, per workspace.
//!
//! Entries are stamped with two counters kept in Postgres:
//! `workspaces.authz_epoch` (moves on changes that can affect many users)
//! and `workspace_members.authz_epoch` (moves on changes for one user).
//! Every check reads both counters together with the member's workspace
//! role in one primary-key lookup, and a cached entry is only used when its
//! stamp still matches. So a change committed by any instance is visible to
//! every instance on the very next check, with or without Redis.
//!
//! On top of that, entries are dropped eagerly when `authz.*` domain events
//! arrive through the event bus (from this instance or, through Redis, from
//! the others): that frees memory early, and it is what pushes access
//! changes to open WebSocket subscriptions.
//!
//! Entries also expire on their own after [`MAX_AGE`], or earlier when the
//! grants change by themselves ([`super::resolve::UserGrants::valid_until`]:
//! an assignment expires, a holding starts or ends), so time-based changes
//! apply at the right second without waiting for the sweeper.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use uuid::Uuid;

use super::{PermissionSet, model::ScopeKey};

/// Longest life of an entry.
pub const MAX_AGE: Duration = Duration::from_secs(60);
/// Entries kept before the cache starts evicting.
const CAPACITY: usize = 10_000;

/// Cache epochs an entry was computed at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    pub workspace_epoch: i64,
    pub member_epoch: i64,
}

/// Permissions granted per scope (the workspace role is not included: it
/// is read fresh on every check).
pub type ScopeGrants = Arc<HashMap<ScopeKey, PermissionSet>>;

struct Entry {
    stamp: Stamp,
    expires: Instant,
    grants: ScopeGrants,
}

/// Grants per `(workspace, user)`.
#[derive(Default)]
pub struct GrantsCache {
    entries: Mutex<HashMap<(Uuid, String), Entry>>,
}

impl GrantsCache {
    /// The cached grants, when computed at the same stamp and still fresh.
    pub fn get(&self, workspace_id: Uuid, user_id: &str, stamp: Stamp) -> Option<ScopeGrants> {
        let entries = self.entries.lock().expect("grants cache lock poisoned");
        entries
            .get(&(workspace_id, user_id.to_string()))
            .filter(|entry| entry.stamp == stamp && entry.expires > Instant::now())
            .map(|entry| entry.grants.clone())
    }

    /// Stores grants for at most `ttl` (capped at [`MAX_AGE`]).
    pub fn put(
        &self,
        workspace_id: Uuid,
        user_id: &str,
        stamp: Stamp,
        ttl: Duration,
        grants: ScopeGrants,
    ) {
        let ttl = ttl.min(MAX_AGE);
        if ttl.is_zero() {
            return;
        }
        let mut entries = self.entries.lock().expect("grants cache lock poisoned");
        if entries.len() >= CAPACITY {
            let now = Instant::now();
            entries.retain(|_, entry| entry.expires > now);
            if entries.len() >= CAPACITY {
                // Still full of live entries: start over rather than track
                // recency. Rare, and only costs recomputations.
                entries.clear();
            }
        }
        entries.insert(
            (workspace_id, user_id.to_string()),
            Entry {
                stamp,
                expires: Instant::now() + ttl,
                grants,
            },
        );
    }

    /// Drops one user's entry.
    pub fn forget_user(&self, workspace_id: Uuid, user_id: &str) {
        let mut entries = self.entries.lock().expect("grants cache lock poisoned");
        entries.remove(&(workspace_id, user_id.to_string()));
    }

    /// Drops every entry of a workspace.
    pub fn forget_workspace(&self, workspace_id: Uuid) {
        let mut entries = self.entries.lock().expect("grants cache lock poisoned");
        entries.retain(|(workspace, _), _| *workspace != workspace_id);
    }

    /// Drops everything (after missed invalidation events).
    pub fn clear(&self) {
        self.entries
            .lock()
            .expect("grants cache lock poisoned")
            .clear();
    }

    pub fn len(&self) -> usize {
        self.entries
            .lock()
            .expect("grants cache lock poisoned")
            .len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stamp(workspace_epoch: i64, member_epoch: i64) -> Stamp {
        Stamp {
            workspace_epoch,
            member_epoch,
        }
    }

    #[test]
    fn entries_are_used_only_at_the_same_stamp() {
        let cache = GrantsCache::default();
        let workspace = Uuid::now_v7();
        cache.put(workspace, "u", stamp(1, 1), MAX_AGE, Arc::default());
        assert!(cache.get(workspace, "u", stamp(1, 1)).is_some());
        assert!(
            cache.get(workspace, "u", stamp(2, 1)).is_none(),
            "workspace moved"
        );
        assert!(
            cache.get(workspace, "u", stamp(1, 2)).is_none(),
            "member moved"
        );
        assert!(cache.get(workspace, "v", stamp(1, 1)).is_none());
    }

    #[test]
    fn entries_expire_and_can_be_forgotten() {
        let cache = GrantsCache::default();
        let workspace = Uuid::now_v7();
        cache.put(workspace, "u", stamp(1, 1), Duration::ZERO, Arc::default());
        assert!(cache.is_empty(), "a zero TTL stores nothing");
        cache.put(
            workspace,
            "u",
            stamp(1, 1),
            Duration::from_millis(1),
            Arc::default(),
        );
        std::thread::sleep(Duration::from_millis(5));
        assert!(cache.get(workspace, "u", stamp(1, 1)).is_none());

        cache.put(workspace, "u", stamp(1, 1), MAX_AGE, Arc::default());
        cache.put(workspace, "v", stamp(1, 1), MAX_AGE, Arc::default());
        cache.forget_user(workspace, "u");
        assert!(cache.get(workspace, "u", stamp(1, 1)).is_none());
        assert!(cache.get(workspace, "v", stamp(1, 1)).is_some());
        cache.forget_workspace(workspace);
        assert!(cache.is_empty());
    }
}
