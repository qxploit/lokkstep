//! The permission catalog: every permission of every module, declared in
//! code.
//!
//! Each module declares its permissions once, in its own file: named
//! constants such as [`tasks::TASK_VIEW`] and a `PERMISSIONS` slice of
//! [`PermissionDef`] describing them. The workspace and access modules live
//! in `catalog/<module>.rs`; tasks and chat declare theirs next to their
//! code (`crate::tasks::permissions`, `crate::chat::permissions`) and are
//! re-exported here under the same short names. [`all`] concatenates the
//! slices in a fixed order. At startup the catalog is
//! written to the `permissions` table ([`crate::rbac::sync`]) so roles can
//! reference permissions with a foreign key.
//!
//! Every permission also gets a dense index (position in the catalog sorted
//! by name) so a set of permissions is a fixed-size bitset
//! ([`crate::rbac::PermissionSet`]).

pub mod access;
pub mod workspace;

/// The chat module's permissions, declared next to its code.
pub use crate::chat::permissions as chat;
/// The tasks module's permissions, declared next to its code.
pub use crate::tasks::permissions as tasks;

use std::{collections::HashMap, sync::OnceLock};

use super::model::ScopeType;
use crate::permissions::Permission;

/// Everything the engine and the UI need to know about one permission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PermissionDef {
    pub permission: Permission,
    /// Module that declares it: "workspace", "access", "tasks", "chat".
    pub module: &'static str,
    /// One sentence shown in the role editor.
    pub description: &'static str,
    /// Scope types where a role holding it may be assigned.
    pub scope_types: &'static [ScopeType],
    /// Resource types it applies to when granted at resource scope. Empty
    /// with [`ScopeType::Resource`] in `scope_types` means "any resource
    /// type" (for example `roles:assign`).
    pub resource_types: &'static [&'static str],
    /// Granted above a private scope, it still applies to it (privacy rule).
    pub crosses_private: bool,
    /// Shown with a warning in the role editor (data export, access admin).
    pub sensitive: bool,
}

impl PermissionDef {
    /// A plain permission: not sensitive, stops at private scopes, no
    /// resource types. Chain [`Self::sensitive`], [`Self::crossing_private`]
    /// and [`Self::on_resources`] to change that.
    pub const fn new(
        permission: Permission,
        module: &'static str,
        scope_types: &'static [ScopeType],
        description: &'static str,
    ) -> Self {
        Self {
            permission,
            module,
            description,
            scope_types,
            resource_types: &[],
            crosses_private: false,
            sensitive: false,
        }
    }

    pub const fn sensitive(mut self) -> Self {
        self.sensitive = true;
        self
    }

    pub const fn crossing_private(mut self) -> Self {
        self.crosses_private = true;
        self
    }

    pub const fn on_resources(mut self, resource_types: &'static [&'static str]) -> Self {
        self.resource_types = resource_types;
        self
    }

    /// May a role holding this permission be assigned at `scope_type` (and,
    /// for resource scopes, on `resource_type`)?
    pub fn allows(&self, scope_type: ScopeType, resource_type: Option<&str>) -> bool {
        if !self.scope_types.contains(&scope_type) {
            return false;
        }
        match (scope_type, resource_type) {
            (ScopeType::Resource, Some(resource_type)) => {
                self.resource_types.is_empty() || self.resource_types.contains(&resource_type)
            }
            _ => true,
        }
    }
}

/// Scope lists shared by the module declarations.
pub(crate) mod scopes {
    use super::ScopeType::{self, *};
    pub const W: &[ScopeType] = &[Workspace];
    pub const WT: &[ScopeType] = &[Workspace, Team];
    pub const WTP: &[ScopeType] = &[Workspace, Team, Project];
    pub const WTR: &[ScopeType] = &[Workspace, Team, Resource];
    pub const WTPR: &[ScopeType] = &[Workspace, Team, Project, Resource];
}

/// Every module's declarations, in a fixed order (workspace, access, tasks,
/// chat).
const MODULES: &[&[PermissionDef]] = &[
    workspace::PERMISSIONS,
    access::PERMISSIONS,
    tasks::PERMISSIONS,
    chat::PERMISSIONS,
];

/// The full catalog in declaration order.
pub fn all() -> &'static [PermissionDef] {
    static ALL: OnceLock<Vec<PermissionDef>> = OnceLock::new();
    ALL.get_or_init(|| MODULES.iter().flat_map(|m| m.iter().copied()).collect())
}

/// Dense index of the catalog: permissions sorted by name, and name ->
/// position.
struct DenseIndex {
    sorted: Vec<Permission>,
    positions: HashMap<&'static str, usize>,
    definitions: HashMap<&'static str, &'static PermissionDef>,
}

fn dense_index() -> &'static DenseIndex {
    static INDEX: OnceLock<DenseIndex> = OnceLock::new();
    INDEX.get_or_init(|| {
        let mut sorted: Vec<Permission> = all().iter().map(|d| d.permission).collect();
        sorted.sort();
        sorted.dedup();
        let positions = sorted
            .iter()
            .enumerate()
            .map(|(index, p)| (p.name(), index))
            .collect();
        let definitions = all().iter().map(|d| (d.permission.name(), d)).collect();
        DenseIndex {
            sorted,
            positions,
            definitions,
        }
    })
}

/// The definition of a permission by name; `None` when the code does not
/// declare it (unknown, or deprecated and removed from the code).
pub fn find(name: &str) -> Option<&'static PermissionDef> {
    dense_index().definitions.get(name).copied()
}

/// Dense index of a permission (its position in the catalog sorted by name).
pub fn index_of(permission: Permission) -> Option<usize> {
    dense_index().positions.get(permission.name()).copied()
}

/// Permission at a dense index.
pub fn at_index(index: usize) -> Option<Permission> {
    dense_index().sorted.get(index).copied()
}

/// Number of distinct permissions in the catalog.
pub fn len() -> usize {
    dense_index().sorted.len()
}

/// Is `name` a well-formed `resource:action` name? Same rule as the CHECK
/// on `permissions.name`: `^[a-z][a-z_]*:[a-z][a-z_]*$`.
pub fn is_valid_name(name: &str) -> bool {
    let Some((resource, action)) = name.split_once(':') else {
        return false;
    };
    let part_ok = |part: &str| {
        part.starts_with(|c: char| c.is_ascii_lowercase())
            && part.chars().all(|c| c.is_ascii_lowercase() || c == '_')
    };
    part_ok(resource) && part_ok(action)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::rbac::{PermissionSet, permission_set::CAPACITY, system_roles};

    #[test]
    fn names_are_unique_and_well_formed() {
        let mut seen = HashSet::new();
        for def in all() {
            let name = def.permission.name();
            assert!(is_valid_name(name), "{name} is not resource:action");
            assert!(seen.insert(name), "{name} is declared twice");
            assert!(!def.scope_types.is_empty(), "{name} has no scope type");
            assert!(!def.description.is_empty(), "{name} has no description");
            if !def.resource_types.is_empty() {
                assert!(
                    def.scope_types.contains(&ScopeType::Resource),
                    "{name} lists resource types but cannot be granted at resource scope"
                );
            }
        }
        assert!(len() <= CAPACITY, "the catalog outgrew PermissionSet");
    }

    #[test]
    fn name_rule_matches_the_database_check() {
        assert!(is_valid_name("task:view"));
        assert!(is_valid_name("members:manage_owners"));
        for bad in [
            "task",
            "Task:view",
            "task:",
            ":view",
            "task:view:x",
            "task-x:view",
            "1:a",
        ] {
            assert!(!is_valid_name(bad), "{bad}");
        }
    }

    #[test]
    fn phase_one_names_are_kept() {
        for permission in Permission::ALL {
            assert!(find(permission.name()).is_some(), "{permission}");
        }
    }

    #[test]
    fn crossing_private_is_only_for_admin_permissions() {
        // These never reveal content, which is why they may cross privacy.
        let allowed: HashSet<&str> = [
            "project:manage_any",
            "channel:manage_any",
            "audit:view",
            "access:explain",
        ]
        .into();
        let crossing: HashSet<&str> = all()
            .iter()
            .filter(|d| d.crosses_private)
            .map(|d| d.permission.name())
            .collect();
        assert_eq!(crossing, allowed);
    }

    #[test]
    fn system_roles_use_cataloged_permissions_allowed_at_their_scope() {
        for role in system_roles::all() {
            for permission in role.permissions {
                let def = find(permission.name())
                    .unwrap_or_else(|| panic!("{} uses unknown {permission}", role.key));
                assert!(
                    def.allows(role.scope_type, role.resource_type),
                    "{} grants {permission} at {:?} {:?}, which it does not allow",
                    role.key,
                    role.scope_type,
                    role.resource_type
                );
            }
        }
    }

    #[test]
    fn dense_index_round_trips() {
        for def in all() {
            let index = index_of(def.permission).unwrap();
            assert_eq!(at_index(index), Some(def.permission));
        }
        let set = PermissionSet::from_permissions(&[tasks::TASK_VIEW]);
        assert!(set.contains(tasks::TASK_VIEW));
    }
}
