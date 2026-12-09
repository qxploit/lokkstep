//! [`PermissionSet`]: a set of catalog permissions as a fixed-size bitset.
//!
//! Resolution unions and intersects many small sets per check; a bitset
//! makes each of those a handful of machine words instead of hash-set work.
//! Bits follow the catalog's dense index (permissions sorted by name), which
//! is computed from the code at startup, so a set is only meaningful inside
//! one process: anything stored or sent elsewhere uses permission names
//! (that is what the serde implementation does).

use std::{
    fmt,
    ops::{BitAnd, BitOr, BitOrAssign, Not},
    sync::OnceLock,
};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::catalog;
use crate::permissions::Permission;

/// 64-bit words per set.
const WORDS: usize = 4;
/// Largest catalog a set can hold (a catalog test checks we stay below).
pub const CAPACITY: usize = WORDS * 64;

/// A set of catalog permissions. Names that the code does not declare
/// (deprecated permissions still stored in custom roles) cannot be inserted,
/// which is exactly the rule "deprecated permissions grant nothing".
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct PermissionSet([u64; WORDS]);

impl PermissionSet {
    pub const EMPTY: PermissionSet = PermissionSet([0; WORDS]);

    /// Adds a permission. Returns false (and changes nothing) when the
    /// permission is not in the catalog.
    pub fn insert(&mut self, permission: Permission) -> bool {
        match catalog::index_of(permission) {
            Some(index) => {
                self.0[index / 64] |= 1 << (index % 64);
                true
            }
            None => false,
        }
    }

    pub fn remove(&mut self, permission: Permission) {
        if let Some(index) = catalog::index_of(permission) {
            self.0[index / 64] &= !(1 << (index % 64));
        }
    }

    pub fn contains(&self, permission: Permission) -> bool {
        catalog::index_of(permission)
            .is_some_and(|index| self.0[index / 64] & (1 << (index % 64)) != 0)
    }

    pub fn is_empty(&self) -> bool {
        self.0.iter().all(|word| *word == 0)
    }

    pub fn len(&self) -> usize {
        self.0.iter().map(|word| word.count_ones() as usize).sum()
    }

    /// True when every permission of `other` is also in `self`.
    pub fn is_superset(&self, other: &PermissionSet) -> bool {
        (*other & !*self).is_empty()
    }

    /// Members, in name order.
    pub fn iter(&self) -> impl Iterator<Item = Permission> + '_ {
        (0..CAPACITY)
            .filter(|index| self.0[index / 64] & (1 << (index % 64)) != 0)
            .filter_map(catalog::at_index)
    }

    /// Member names, in name order.
    pub fn names(&self) -> Vec<&'static str> {
        self.iter().map(Permission::name).collect()
    }

    pub fn from_permissions(permissions: &[Permission]) -> Self {
        let mut set = Self::EMPTY;
        for permission in permissions {
            set.insert(*permission);
        }
        set
    }

    /// Builds a set from stored names. Unknown names (deprecated
    /// permissions) are skipped: they grant nothing.
    pub fn from_names<I, S>(names: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut set = Self::EMPTY;
        for name in names {
            if let Some(def) = catalog::find(name.as_ref()) {
                set.insert(def.permission);
            }
        }
        set
    }

    /// Every permission flagged `crosses_private`: the only ones that still
    /// apply when granted above a private scope.
    pub fn crosses_private_mask() -> PermissionSet {
        static MASK: OnceLock<PermissionSet> = OnceLock::new();
        *MASK.get_or_init(|| {
            let mut set = PermissionSet::EMPTY;
            for def in catalog::all().iter().filter(|d| d.crosses_private) {
                set.insert(def.permission);
            }
            set
        })
    }
}

impl BitOr for PermissionSet {
    type Output = PermissionSet;
    fn bitor(mut self, other: PermissionSet) -> PermissionSet {
        self |= other;
        self
    }
}

impl BitOrAssign for PermissionSet {
    fn bitor_assign(&mut self, other: PermissionSet) {
        for (word, other_word) in self.0.iter_mut().zip(other.0) {
            *word |= other_word;
        }
    }
}

impl BitAnd for PermissionSet {
    type Output = PermissionSet;
    fn bitand(mut self, other: PermissionSet) -> PermissionSet {
        for (word, other_word) in self.0.iter_mut().zip(other.0) {
            *word &= other_word;
        }
        self
    }
}

impl Not for PermissionSet {
    type Output = PermissionSet;
    fn not(mut self) -> PermissionSet {
        for word in self.0.iter_mut() {
            *word = !*word;
        }
        self
    }
}

impl fmt::Debug for PermissionSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.names()).finish()
    }
}

/// Serialized as a list of permission names, never as raw bits (bit
/// positions depend on the catalog of the running build).
impl Serialize for PermissionSet {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.names())
    }
}

impl<'de> Deserialize<'de> for PermissionSet {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let names = Vec::<String>::deserialize(deserializer)?;
        Ok(PermissionSet::from_names(names))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rbac::catalog::{access, chat, tasks, workspace};

    #[test]
    fn set_operations() {
        let mut a = PermissionSet::from_permissions(&[tasks::TASK_VIEW, chat::CHANNEL_VIEW]);
        let b = PermissionSet::from_permissions(&[tasks::TASK_VIEW, access::AUDIT_VIEW]);
        assert_eq!(a.len(), 2);
        assert!(a.contains(tasks::TASK_VIEW));
        assert!(!a.contains(access::AUDIT_VIEW));
        assert_eq!((a & b).names(), vec!["task:view"]);
        assert_eq!((a | b).len(), 3);
        assert!((a | b).is_superset(&a));
        assert!(!a.is_superset(&b));
        a.remove(tasks::TASK_VIEW);
        assert_eq!(a.names(), vec!["channel:view"]);
        assert!(PermissionSet::EMPTY.is_empty());
    }

    #[test]
    fn unknown_permissions_are_never_members() {
        let mut set = PermissionSet::EMPTY;
        assert!(!set.insert(Permission::new("legacy:removed")));
        assert!(set.is_empty());
        let set = PermissionSet::from_names(["task:view", "legacy:removed"]);
        assert_eq!(set.names(), vec!["task:view"]);
    }

    #[test]
    fn crosses_private_mask_holds_the_flagged_permissions() {
        let mask = PermissionSet::crosses_private_mask();
        assert!(mask.contains(access::ACCESS_EXPLAIN));
        assert!(mask.contains(tasks::PROJECT_MANAGE_ANY));
        assert!(!mask.contains(tasks::TASK_VIEW));
        assert!(!mask.contains(workspace::WORKSPACE_VIEW));
    }

    #[test]
    fn serializes_as_names_and_round_trips() {
        let set = PermissionSet::from_permissions(&[workspace::MEMBERS_VIEW, tasks::TASK_VIEW]);
        let json = serde_json::to_value(set).unwrap();
        assert_eq!(json, serde_json::json!(["members:view", "task:view"]));
        let back: PermissionSet = serde_json::from_value(json).unwrap();
        assert_eq!(back, set);
    }
}
