//! Groups and teams: named sets of workspace members.
//!
//! Both are principals (a role granted to a group applies to its members).
//! Teams are also scopes and own projects and channels; their members get
//! the implicit `team_member` role on the team, and leads `team_lead` too
//! (see [`super::scopes`]). Team leads manage their team's members without
//! being workspace admins.

use serde_json::json;
use uuid::Uuid;

use super::{
    assignments::revoke_live_assignment,
    audit::{AuditEntry, actions},
    catalog::{
        access::{GROUP_MANAGE_MEMBERS, GROUPS_MANAGE},
        workspace::WORKSPACE_VIEW,
    },
    errors,
    events::{Affects, ChangeSet, kinds},
    model::{GROUP_COLUMNS, GroupKind, GroupRecord, PrincipalRef, ScopeKey, ScopeType},
    repo,
    service::{AccessService, check_version, clean_description, clean_name},
    system_roles,
};
use crate::{
    AppError,
    auth::Viewer,
    permissions::{Decision, Scope},
};

/// Members added or removed per call.
pub const MAX_MEMBERS_PER_CALL: usize = 100;
const MAX_GROUP_NAME_CHARS: usize = 80;
const MAX_GROUP_DESCRIPTION_CHARS: usize = 500;
const MAX_ICON_CHARS: usize = 64;

/// `^[a-z0-9][a-z0-9_-]{1,39}$`, the CHECK on `groups.handle`.
pub fn is_valid_handle(handle: &str) -> bool {
    let mut chars = handle.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && (2..=40).contains(&handle.len())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

/// `^#[0-9a-f]{6}$`, the CHECK on `groups.color`.
pub fn is_valid_color(color: &str) -> bool {
    color.len() == 7
        && color.starts_with('#')
        && color[1..]
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
}

fn clean_handle(raw: &str) -> Result<String, AppError> {
    let handle = raw.trim().trim_start_matches('@').to_lowercase();
    if !is_valid_handle(&handle) {
        return Err(errors::invalid_input(
            "INVALID_GROUP_HANDLE",
            "A handle has 2 to 40 characters: lowercase letters, digits, '-' and '_', starting with a letter or digit.",
        ));
    }
    Ok(handle)
}

fn clean_color(raw: Option<&str>) -> Result<Option<String>, AppError> {
    let Some(color) = raw
        .map(|c| c.trim().to_lowercase())
        .filter(|c| !c.is_empty())
    else {
        return Ok(None);
    };
    if !is_valid_color(&color) {
        return Err(errors::invalid_input(
            "INVALID_COLOR",
            "A color is written #rrggbb (six hexadecimal digits).",
        ));
    }
    Ok(Some(color))
}

fn clean_icon(raw: Option<&str>) -> Result<Option<String>, AppError> {
    let Some(icon) = raw.map(str::trim).filter(|i| !i.is_empty()) else {
        return Ok(None);
    };
    if icon.chars().count() > MAX_ICON_CHARS {
        return Err(errors::invalid_input(
            "INVALID_ICON",
            format!("An icon name can have at most {MAX_ICON_CHARS} characters."),
        ));
    }
    Ok(Some(icon.to_string()))
}

/// Input of `createGroup`.
#[derive(Debug, Clone)]
pub struct CreateGroup {
    pub workspace_id: Uuid,
    pub kind: GroupKind,
    pub name: String,
    pub handle: String,
    pub description: Option<String>,
    pub icon: Option<String>,
    pub color: Option<String>,
    pub member_ids: Vec<String>,
}

/// Input of `updateGroup`; `None` fields are left unchanged.
#[derive(Debug, Clone, Default)]
pub struct UpdateGroup {
    pub group_id: Uuid,
    pub expected_version: Option<i32>,
    pub name: Option<String>,
    pub handle: Option<String>,
    pub description: Option<String>,
    pub icon: Option<String>,
    pub color: Option<String>,
}

/// Scope where the members of `group` are managed: the team itself for a
/// team (so team leads can), the workspace for a group.
fn membership_scope(group: &GroupRecord) -> Scope {
    match group.kind {
        GroupKind::Team => Scope::Team {
            workspace_id: group.workspace_id,
            team_id: group.id,
        },
        GroupKind::Group => Scope::Workspace(group.workspace_id),
    }
}

/// Audits the implicit team role a membership change gives or takes.
async fn audit_team_membership(
    connection: &mut sqlx::PgConnection,
    group: &GroupRecord,
    user_id: &str,
    role_key: &str,
    granted: bool,
    actor: &str,
) -> Result<(), AppError> {
    if group.kind != GroupKind::Team {
        return Ok(());
    }
    let action = if granted {
        actions::MEMBERSHIP_GRANTED
    } else {
        actions::MEMBERSHIP_REVOKED
    };
    AuditEntry::new(action, Some(actor))
        .target(user_id)
        .role_key(role_key)
        .principal(&PrincipalRef::User(user_id.to_string()))
        .scope(ScopeKey::new(ScopeType::Team, group.id), None)
        .via_group(group.id)
        .write(connection, group.workspace_id)
        .await
}

impl<'a> AccessService<'a> {
    /// Loads a live group for a write and locks its workspace.
    async fn live_group_for_write(
        &self,
        group_id: Uuid,
    ) -> Result<(sqlx::Transaction<'a, sqlx::Postgres>, GroupRecord), AppError> {
        let not_found = || AppError::NotFound("Group not found.".into());
        let group = repo::find_group(self.db, group_id)
            .await?
            .filter(|g| g.deleted_at.is_none())
            .ok_or_else(not_found)?;
        let mut tx = self.begin(group.workspace_id).await?;
        let group = repo::find_group(&mut *tx, group_id)
            .await?
            .filter(|g| g.deleted_at.is_none())
            .ok_or_else(not_found)?;
        Ok((tx, group))
    }

    /// Adds members inside the caller's transaction, auditing each one
    /// actually added. Returns the user ids added.
    async fn insert_members(
        &self,
        tx: &mut sqlx::PgConnection,
        group: &GroupRecord,
        user_ids: &[String],
        actor: &str,
    ) -> Result<Vec<String>, AppError> {
        let mut added = Vec::new();
        for user_id in user_ids {
            if !repo::is_member(&mut *tx, group.workspace_id, user_id).await? {
                return Err(errors::invalid_principal(format!(
                    "{user_id} is not a member of the workspace."
                )));
            }
            let inserted: Option<String> = sqlx::query_scalar(
                "INSERT INTO group_members (workspace_id, group_id, user_id, added_by)
                 VALUES ($1, $2, $3, $4)
                 ON CONFLICT (group_id, user_id) DO NOTHING
                 RETURNING user_id",
            )
            .bind(group.workspace_id)
            .bind(group.id)
            .bind(user_id)
            .bind(actor)
            .fetch_optional(&mut *tx)
            .await?;
            if inserted.is_none() {
                continue; // already a member
            }
            AuditEntry::new(actions::GROUP_MEMBER_ADDED, Some(actor))
                .target(user_id)
                .principal(&PrincipalRef::Group(group.id))
                .via_group(group.id)
                .write(&mut *tx, group.workspace_id)
                .await?;
            audit_team_membership(
                tx,
                group,
                user_id,
                system_roles::TEAM_MEMBER.key,
                true,
                actor,
            )
            .await?;
            added.push(user_id.clone());
        }
        Ok(added)
    }

    /// Creates a group or a team, with optional first members. Needs
    /// `groups:manage`.
    pub async fn create_group(
        &self,
        viewer: &Viewer,
        input: CreateGroup,
    ) -> Result<GroupRecord, AppError> {
        self.ready().await?;
        let name = clean_name(
            &input.name,
            MAX_GROUP_NAME_CHARS,
            "INVALID_GROUP_NAME",
            "name",
        )?;
        let handle = clean_handle(&input.handle)?;
        let description =
            clean_description(input.description.as_deref(), MAX_GROUP_DESCRIPTION_CHARS)?;
        let icon = clean_icon(input.icon.as_deref())?;
        let color = clean_color(input.color.as_deref())?;
        let mut member_ids = input.member_ids.clone();
        member_ids.sort();
        member_ids.dedup();
        if member_ids.len() > MAX_MEMBERS_PER_CALL {
            return Err(errors::too_many_items(format!(
                "Add at most {MAX_MEMBERS_PER_CALL} members at once."
            )));
        }

        let workspace_id = input.workspace_id;
        let mut tx = self.begin(workspace_id).await?;
        self.require(viewer, GROUPS_MANAGE, Scope::Workspace(workspace_id))
            .await?;
        let inserted = sqlx::query_as::<_, GroupRecord>(&format!(
            "INSERT INTO groups AS g (workspace_id, kind, name, handle, description, icon, color, created_by)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
             RETURNING {GROUP_COLUMNS}"
        ))
        .bind(workspace_id)
        .bind(input.kind)
        .bind(&name)
        .bind(&handle)
        .bind(&description)
        .bind(&icon)
        .bind(&color)
        .bind(&viewer.user_id)
        .fetch_one(&mut *tx)
        .await;
        let group = match inserted {
            Ok(group) => group,
            Err(error) if errors::is_unique_violation(&error, "groups_handle_unique") => {
                return Err(errors::group_handle_taken(&handle));
            }
            Err(error) => return Err(error.into()),
        };
        AuditEntry::new(actions::GROUP_CREATED, Some(&viewer.user_id))
            .principal(&PrincipalRef::Group(group.id))
            .details(json!({ "kind": group.kind, "name": name, "handle": handle }))
            .write(&mut tx, workspace_id)
            .await?;
        let mut changes = ChangeSet::new(workspace_id);
        changes
            .record(
                &mut tx,
                kinds::GROUP_CREATED,
                json!({ "groupId": group.id, "kind": group.kind, "actorUserId": viewer.user_id }),
                Affects::Nobody,
            )
            .await?;
        let added = self
            .insert_members(&mut tx, &group, &member_ids, &viewer.user_id)
            .await?;
        if !added.is_empty() {
            changes
                .record(
                    &mut tx,
                    kinds::GROUP_MEMBERS_ADDED,
                    json!({ "groupId": group.id, "kind": group.kind, "userIds": added }),
                    Affects::users(added.clone()),
                )
                .await?;
            changes.touch_users(added);
        }
        self.commit(tx, changes).await?;
        Ok(group)
    }

    /// Renames or re-describes a group. Needs `groups:manage`.
    pub async fn update_group(
        &self,
        viewer: &Viewer,
        input: UpdateGroup,
    ) -> Result<GroupRecord, AppError> {
        self.ready().await?;
        let name = input
            .name
            .as_deref()
            .map(|raw| clean_name(raw, MAX_GROUP_NAME_CHARS, "INVALID_GROUP_NAME", "name"))
            .transpose()?;
        let handle = input.handle.as_deref().map(clean_handle).transpose()?;
        let description = input
            .description
            .as_deref()
            .map(|raw| clean_description(Some(raw), MAX_GROUP_DESCRIPTION_CHARS))
            .transpose()?;
        let icon = input
            .icon
            .as_deref()
            .map(|raw| clean_icon(Some(raw)))
            .transpose()?;
        let color = input
            .color
            .as_deref()
            .map(|raw| clean_color(Some(raw)))
            .transpose()?;

        let (mut tx, group) = self.live_group_for_write(input.group_id).await?;
        self.require(viewer, GROUPS_MANAGE, Scope::Workspace(group.workspace_id))
            .await?;
        check_version(input.expected_version, group.version)?;
        let new_handle = handle.unwrap_or_else(|| group.handle.clone());
        let updated = sqlx::query_as::<_, GroupRecord>(&format!(
            "UPDATE groups AS g
                SET name = $2, handle = $3, description = $4, icon = $5, color = $6,
                    version = version + 1, updated_at = now()
              WHERE g.id = $1
              RETURNING {GROUP_COLUMNS}"
        ))
        .bind(group.id)
        .bind(name.unwrap_or_else(|| group.name.clone()))
        .bind(&new_handle)
        .bind(description.unwrap_or_else(|| group.description.clone()))
        .bind(icon.unwrap_or_else(|| group.icon.clone()))
        .bind(color.unwrap_or_else(|| group.color.clone()))
        .fetch_one(&mut *tx)
        .await;
        let updated = match updated {
            Ok(updated) => updated,
            Err(error) if errors::is_unique_violation(&error, "groups_handle_unique") => {
                return Err(errors::group_handle_taken(&new_handle));
            }
            Err(error) => return Err(error.into()),
        };
        let mut changes = ChangeSet::new(group.workspace_id);
        changes
            .record(
                &mut tx,
                kinds::GROUP_UPDATED,
                json!({ "groupId": group.id, "kind": group.kind, "actorUserId": viewer.user_id }),
                Affects::Nobody,
            )
            .await?;
        self.commit(tx, changes).await?;
        Ok(updated)
    }

    /// Soft-deletes a group or team. Needs `groups:manage`. A team that
    /// still owns projects or channels cannot be deleted (TEAM_HAS_CONTENT).
    /// Assignments to the group, and at the team's scope, are revoked.
    pub async fn delete_group(&self, viewer: &Viewer, group_id: Uuid) -> Result<Uuid, AppError> {
        self.ready().await?;
        let (mut tx, group) = self.live_group_for_write(group_id).await?;
        let workspace_id = group.workspace_id;
        self.require(viewer, GROUPS_MANAGE, Scope::Workspace(workspace_id))
            .await?;
        if group.kind == GroupKind::Team {
            let mut content = 0;
            for check in self.engine.registry().team_content() {
                content += check.items_in_team(self.db, group.id).await?;
            }
            if content > 0 {
                return Err(errors::team_has_content(content));
            }
        }
        let mut changes = ChangeSet::new(workspace_id);
        let principal = PrincipalRef::Group(group.id);
        let members: Vec<String> = sqlx::query_scalar(
            "SELECT user_id FROM group_members WHERE group_id = $1 ORDER BY user_id",
        )
        .bind(group.id)
        .fetch_all(&mut *tx)
        .await?;
        for assignment in
            repo::live_assignments_of_principal(&mut *tx, workspace_id, &principal).await?
        {
            revoke_live_assignment(
                &mut tx,
                &mut changes,
                &assignment,
                Some(&viewer.user_id),
                "principal_deleted",
                None,
            )
            .await?;
        }
        if group.kind == GroupKind::Team {
            let team = ScopeKey::new(ScopeType::Team, group.id);
            for assignment in repo::live_assignments_at_scope(&mut *tx, workspace_id, team).await? {
                revoke_live_assignment(
                    &mut tx,
                    &mut changes,
                    &assignment,
                    Some(&viewer.user_id),
                    "scope_deleted",
                    None,
                )
                .await?;
            }
        }
        sqlx::query("UPDATE groups SET deleted_at = now(), updated_at = now(), version = version + 1 WHERE id = $1")
            .bind(group.id)
            .execute(&mut *tx)
            .await?;
        AuditEntry::new(actions::GROUP_DELETED, Some(&viewer.user_id))
            .principal(&principal)
            .details(json!({ "kind": group.kind, "name": group.name, "handle": group.handle, "members": members.len() }))
            .write(&mut tx, workspace_id)
            .await?;
        changes
            .record(
                &mut tx,
                kinds::GROUP_DELETED,
                json!({ "groupId": group.id, "kind": group.kind, "actorUserId": viewer.user_id }),
                Affects::users(members.clone()),
            )
            .await?;
        changes.touch_users(members);
        self.commit(tx, changes).await?;
        Ok(group.id)
    }

    /// Adds members. Needs `group:manage_members` on the workspace, or on
    /// the team for a team (team leads have it there).
    pub async fn add_group_members(
        &self,
        viewer: &Viewer,
        group_id: Uuid,
        user_ids: &[String],
    ) -> Result<GroupRecord, AppError> {
        self.ready().await?;
        if user_ids.len() > MAX_MEMBERS_PER_CALL {
            return Err(errors::too_many_items(format!(
                "Add at most {MAX_MEMBERS_PER_CALL} members at once."
            )));
        }
        let (mut tx, group) = self.live_group_for_write(group_id).await?;
        self.require(viewer, WORKSPACE_VIEW, Scope::Workspace(group.workspace_id))
            .await?;
        self.require(viewer, GROUP_MANAGE_MEMBERS, membership_scope(&group))
            .await?;
        let mut wanted = user_ids.to_vec();
        wanted.sort();
        wanted.dedup();
        let added = self
            .insert_members(&mut tx, &group, &wanted, &viewer.user_id)
            .await?;
        let mut changes = ChangeSet::new(group.workspace_id);
        if !added.is_empty() {
            changes
                .record(
                    &mut tx,
                    kinds::GROUP_MEMBERS_ADDED,
                    json!({ "groupId": group.id, "kind": group.kind, "userIds": added, "actorUserId": viewer.user_id }),
                    Affects::users(added.clone()),
                )
                .await?;
            changes.touch_users(added);
        }
        self.commit(tx, changes).await?;
        Ok(group)
    }

    /// Removes members. Anyone may remove themselves; removing others needs
    /// `group:manage_members` (see [`Self::add_group_members`]).
    pub async fn remove_group_members(
        &self,
        viewer: &Viewer,
        group_id: Uuid,
        user_ids: &[String],
    ) -> Result<GroupRecord, AppError> {
        self.ready().await?;
        if user_ids.len() > MAX_MEMBERS_PER_CALL {
            return Err(errors::too_many_items(format!(
                "Remove at most {MAX_MEMBERS_PER_CALL} members at once."
            )));
        }
        let (mut tx, group) = self.live_group_for_write(group_id).await?;
        self.require(viewer, WORKSPACE_VIEW, Scope::Workspace(group.workspace_id))
            .await?;
        let only_self = user_ids.iter().all(|id| *id == viewer.user_id);
        if !only_self {
            self.require(viewer, GROUP_MANAGE_MEMBERS, membership_scope(&group))
                .await?;
        }
        let removed: Vec<(String, bool)> = sqlx::query_as(
            "DELETE FROM group_members WHERE group_id = $1 AND user_id = ANY($2)
             RETURNING user_id, is_lead",
        )
        .bind(group.id)
        .bind(user_ids)
        .fetch_all(&mut *tx)
        .await?;
        let mut changes = ChangeSet::new(group.workspace_id);
        for (user_id, was_lead) in &removed {
            AuditEntry::new(actions::GROUP_MEMBER_REMOVED, Some(&viewer.user_id))
                .target(user_id)
                .principal(&PrincipalRef::Group(group.id))
                .via_group(group.id)
                .write(&mut tx, group.workspace_id)
                .await?;
            audit_team_membership(
                &mut tx,
                &group,
                user_id,
                system_roles::TEAM_MEMBER.key,
                false,
                &viewer.user_id,
            )
            .await?;
            if *was_lead {
                audit_team_membership(
                    &mut tx,
                    &group,
                    user_id,
                    system_roles::TEAM_LEAD.key,
                    false,
                    &viewer.user_id,
                )
                .await?;
            }
        }
        let removed_ids: Vec<String> = removed.into_iter().map(|(id, _)| id).collect();
        if !removed_ids.is_empty() {
            changes
                .record(
                    &mut tx,
                    kinds::GROUP_MEMBERS_REMOVED,
                    json!({ "groupId": group.id, "kind": group.kind, "userIds": removed_ids, "actorUserId": viewer.user_id }),
                    Affects::users(removed_ids.clone()),
                )
                .await?;
            changes.touch_users(removed_ids);
        }
        self.commit(tx, changes).await?;
        Ok(group)
    }

    /// Makes a member lead (or not). Needs `groups:manage`, or being a lead
    /// of the group. Returns the membership.
    pub async fn set_group_lead(
        &self,
        viewer: &Viewer,
        group_id: Uuid,
        user_id: &str,
        is_lead: bool,
    ) -> Result<super::model::GroupMemberRecord, AppError> {
        self.ready().await?;
        let (mut tx, group) = self.live_group_for_write(group_id).await?;
        let workspace = Scope::Workspace(group.workspace_id);
        self.require(viewer, WORKSPACE_VIEW, workspace).await?;
        let manages_groups = self
            .authorizer
            .check(viewer, GROUPS_MANAGE, workspace)
            .await?
            == Decision::Allow;
        if !manages_groups {
            let viewer_leads: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM group_members
                                 WHERE group_id = $1 AND user_id = $2 AND is_lead)",
            )
            .bind(group.id)
            .bind(&viewer.user_id)
            .fetch_one(&mut *tx)
            .await?;
            if !viewer_leads {
                return Err(AppError::Forbidden(
                    "You need the `groups:manage` permission or to lead this group.".into(),
                ));
            }
        }
        let previous: Option<bool> = sqlx::query_scalar(
            "SELECT is_lead FROM group_members WHERE group_id = $1 AND user_id = $2",
        )
        .bind(group.id)
        .bind(user_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(previous) = previous else {
            return Err(errors::invalid_principal(
                "This person is not a member of the group.",
            ));
        };
        let member: super::model::GroupMemberRecord = sqlx::query_as(
            "UPDATE group_members SET is_lead = $3 WHERE group_id = $1 AND user_id = $2
             RETURNING group_id, user_id, is_lead, added_at",
        )
        .bind(group.id)
        .bind(user_id)
        .bind(is_lead)
        .fetch_one(&mut *tx)
        .await?;
        let mut changes = ChangeSet::new(group.workspace_id);
        if previous != is_lead {
            AuditEntry::new(actions::GROUP_LEAD_CHANGED, Some(&viewer.user_id))
                .target(user_id)
                .principal(&PrincipalRef::Group(group.id))
                .via_group(group.id)
                .details(json!({ "isLead": is_lead }))
                .write(&mut tx, group.workspace_id)
                .await?;
            audit_team_membership(
                &mut tx,
                &group,
                user_id,
                system_roles::TEAM_LEAD.key,
                is_lead,
                &viewer.user_id,
            )
            .await?;
            changes
                .record(
                    &mut tx,
                    kinds::GROUP_LEAD_CHANGED,
                    json!({ "groupId": group.id, "kind": group.kind, "userId": user_id, "isLead": is_lead, "actorUserId": viewer.user_id }),
                    Affects::users(vec![user_id.to_string()]),
                )
                .await?;
            changes.touch_users([user_id]);
        }
        self.commit(tx, changes).await?;
        Ok(member)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_and_colors_follow_the_database_checks() {
        for good in ["design", "ops-team", "q4_2027", "a1"] {
            assert!(is_valid_handle(good), "{good}");
        }
        for bad in ["a", "-ops", "Design", "with space", &"a".repeat(41)] {
            assert!(!is_valid_handle(bad), "{bad}");
        }
        assert_eq!(clean_handle(" @Design ").unwrap(), "design");
        assert!(is_valid_color("#a1b2c3"));
        for bad in ["a1b2c3", "#A1B2C3x", "#12345", "#ggg000"] {
            assert!(!is_valid_color(bad), "{bad}");
        }
        assert_eq!(
            clean_color(Some("#A1B2C3")).unwrap().as_deref(),
            Some("#a1b2c3")
        );
    }
}
