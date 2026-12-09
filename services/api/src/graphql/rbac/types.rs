//! GraphQL object types of the access API. Each wraps a record and loads
//! related objects lazily through [`AccessService`]. Nested fields trust the
//! check made where the parent was fetched (a `Department` is only handed
//! out to someone with `org:view` in its workspace), except lists that span
//! workspaces, which check again.

use async_graphql::{
    Context, ID, Json, Object, ResultExt, SimpleObject, Union, connection::Connection,
};
use chrono::{DateTime, Utc};
use serde_json::json;
use uuid::Uuid;

use super::{
    access_service,
    pagination::{connection, decode_cursor, page_size},
};
use crate::{
    AppError,
    auth::display_name_for,
    graphql::{current_viewer, types::User},
    permissions::Permission,
    rbac::{
        AccessDecision, AccessExplanation, AccessService, GroupKind, PrincipalRef, PrincipalType,
        ScopeKey, ScopeType,
        audit::AuditRecord,
        catalog::{self, access::ROLES_VIEW},
        model::{
            AssignmentRecord, DepartmentRecord, GroupMemberRecord, GroupRecord, HolderRecord,
            PositionRecord, RoleRecord,
        },
        queries::{AssignmentFilter, EffectivePermission, PermissionInfoRecord},
        repo,
        resolve::{AccessPath, GrantSource},
        roles::RoleChangePreview,
        scopes::ChainEntry,
    },
};

/// Counts are shown as GraphQL `Int` (32-bit).
fn int(count: i64) -> i32 {
    i32::try_from(count).unwrap_or(i32::MAX)
}

/// A user by id. Users removed from Lokkstep still show with their id.
pub async fn load_user(service: &AccessService<'_>, user_id: &str) -> Result<User, AppError> {
    let row: Option<(Option<String>, Option<String>)> =
        sqlx::query_as("SELECT email, display_name FROM users WHERE id = $1")
            .bind(user_id)
            .fetch_optional(service.db)
            .await?;
    let (email, display_name) = row.unwrap_or_default();
    Ok(User {
        id: ID(user_id.to_string()),
        display_name: display_name_for(display_name.as_deref(), email.as_deref(), user_id),
        email,
    })
}

async fn load_users(
    service: &AccessService<'_>,
    user_ids: &[String],
) -> Result<Vec<User>, AppError> {
    let mut users = Vec::with_capacity(user_ids.len());
    for user_id in user_ids {
        users.push(load_user(service, user_id).await?);
    }
    Ok(users)
}

// ------------------------------------------------------------- permissions

/// One permission of the catalog.
#[derive(SimpleObject, Clone)]
pub struct PermissionInfo {
    /// `resource:action`, e.g. `task:view`.
    pub name: String,
    /// Module that declares it: workspace, access, tasks, chat.
    pub module: String,
    pub description: String,
    /// Scope types where a role holding it may be assigned.
    pub scope_types: Vec<ScopeType>,
    /// Resource types it applies to at resource scope (empty = any).
    pub resource_types: Vec<String>,
    /// Still applies when granted above a private scope.
    pub crosses_private: bool,
    /// Shown with a warning in the role editor.
    pub sensitive: bool,
    /// No longer declared in code: grants nothing.
    pub deprecated: bool,
}

impl From<PermissionInfoRecord> for PermissionInfo {
    fn from(record: PermissionInfoRecord) -> Self {
        Self {
            name: record.name,
            module: record.module,
            description: record.description,
            scope_types: record.scope_types,
            resource_types: record.resource_types,
            crosses_private: record.crosses_private,
            sensitive: record.sensitive,
            deprecated: record.deprecated,
        }
    }
}

impl PermissionInfo {
    /// From the code catalog.
    pub fn of(permission: Permission) -> Self {
        let def = catalog::find(permission.name());
        Self {
            name: permission.name().to_string(),
            module: def.map(|d| d.module).unwrap_or_default().to_string(),
            description: def.map(|d| d.description).unwrap_or_default().to_string(),
            scope_types: def.map(|d| d.scope_types.to_vec()).unwrap_or_default(),
            resource_types: def
                .map(|d| d.resource_types.iter().map(|t| t.to_string()).collect())
                .unwrap_or_default(),
            crosses_private: def.is_some_and(|d| d.crosses_private),
            sensitive: def.is_some_and(|d| d.sensitive),
            deprecated: def.is_none(),
        }
    }
}

// ------------------------------------------------------------------ scopes

/// A scope with its display name.
#[derive(SimpleObject, Clone)]
#[graphql(name = "Scope")]
pub struct ScopeNode {
    #[graphql(name = "type")]
    pub scope_type: ScopeType,
    pub id: ID,
    pub resource_type: Option<String>,
    /// Display name of the scope (workspace, team, project, channel name,
    /// task identifier); "(deleted)" when it no longer exists.
    pub label: String,
    pub is_private: bool,
}

/// Builds a [`ScopeNode`]. `is_private` is looked up when not known.
pub async fn scope_node(
    service: &AccessService<'_>,
    key: ScopeKey,
    resource_type: Option<&str>,
    is_private: Option<bool>,
) -> Result<ScopeNode, AppError> {
    let registry = service.engine.registry();
    let label = registry
        .label(service.db, key, resource_type)
        .await?
        .unwrap_or_else(|| "(deleted)".to_string());
    let is_private = match is_private {
        Some(known) => known,
        None if key.scope_type == ScopeType::Workspace => false,
        None => match registry.resolver(key.scope_type, resource_type) {
            Some(resolver) => resolver
                .resolve(service.db, key.id)
                .await?
                .is_some_and(|resolved| resolved.target().is_private),
            None => false,
        },
    };
    Ok(ScopeNode {
        scope_type: key.scope_type,
        id: ID(key.id.to_string()),
        resource_type: resource_type.map(str::to_string),
        label,
        is_private,
    })
}

async fn chain_nodes(
    service: &AccessService<'_>,
    chain: &[ChainEntry],
) -> Result<Vec<ScopeNode>, AppError> {
    let mut nodes = Vec::with_capacity(chain.len());
    for entry in chain {
        nodes.push(
            scope_node(
                service,
                entry.key,
                entry.resource_type,
                Some(entry.is_private),
            )
            .await?,
        );
    }
    Ok(nodes)
}

// -------------------------------------------------------------- principals

/// Who a role is granted to.
#[derive(Union)]
#[graphql(name = "Principal")]
pub enum PrincipalNode {
    User(User),
    Group(GroupNode),
    Position(PositionNode),
    Department(DepartmentNode),
}

/// Loads a principal (deleted groups, positions and departments included,
/// so history stays readable).
pub async fn principal_node(
    service: &AccessService<'_>,
    principal: &PrincipalRef,
) -> Result<PrincipalNode, AppError> {
    let missing = || AppError::NotFound("Principal not found.".into());
    Ok(match principal {
        PrincipalRef::User(id) => PrincipalNode::User(load_user(service, id).await?),
        PrincipalRef::Group(id) => PrincipalNode::Group(GroupNode(
            repo::find_group(service.db, *id)
                .await?
                .ok_or_else(missing)?,
        )),
        PrincipalRef::Position(id) => PrincipalNode::Position(PositionNode(
            repo::find_position(service.db, *id)
                .await?
                .ok_or_else(missing)?,
        )),
        PrincipalRef::Department(id) => PrincipalNode::Department(DepartmentNode(
            repo::find_department(service.db, *id)
                .await?
                .ok_or_else(missing)?,
        )),
    })
}

/// One step between a principal and the person it applies to.
#[derive(SimpleObject)]
pub struct ViaStep {
    pub principal: PrincipalNode,
}

async fn via_steps(
    service: &AccessService<'_>,
    via: &[PrincipalRef],
) -> Result<Vec<ViaStep>, AppError> {
    let mut steps = Vec::with_capacity(via.len());
    for principal in via {
        steps.push(ViaStep {
            principal: principal_node(service, principal).await?,
        });
    }
    Ok(steps)
}

// ------------------------------------------------------------------- roles

/// A role, seen from one workspace (`workspace_id`): system roles are
/// shared, so their assignments are listed for that workspace only.
pub struct RoleNode {
    pub record: RoleRecord,
    pub workspace_id: Option<Uuid>,
}

impl RoleNode {
    pub fn new(record: RoleRecord, workspace_id: Option<Uuid>) -> Self {
        let workspace_id = record.workspace_id.or(workspace_id);
        Self {
            record,
            workspace_id,
        }
    }
}

#[Object(name = "Role")]
impl RoleNode {
    async fn id(&self) -> ID {
        ID(self.record.id.to_string())
    }

    /// Stable key, e.g. `project_lead` or `finance_reviewer`.
    async fn key(&self) -> &str {
        &self.record.key
    }

    async fn name(&self) -> &str {
        &self.record.name
    }

    async fn description(&self) -> &str {
        &self.record.description
    }

    /// Defined in code; cannot be edited or deleted.
    async fn is_system(&self) -> bool {
        self.record.is_system
    }

    async fn assignable_scope_types(&self) -> &[ScopeType] {
        &self.record.assignable_scope_types
    }

    async fn resource_type(&self) -> Option<&str> {
        self.record.resource_type.as_deref()
    }

    /// Permission names, sorted.
    async fn permissions(&self) -> &[String] {
        &self.record.permissions
    }

    /// Live assignments in the workspace; requires roles:view.
    async fn assignments(
        &self,
        ctx: &Context<'_>,
        first: Option<i32>,
        after: Option<String>,
    ) -> async_graphql::Result<Connection<String, AssignmentNode>> {
        async {
            let Some(workspace_id) = self.workspace_id else {
                return Ok(Connection::new(false, false));
            };
            let viewer = current_viewer(ctx).await?;
            let service = access_service(ctx)?;
            let limit = page_size(first)?;
            let after_id: Option<Uuid> = decode_cursor("assignments", after.as_deref())?;
            let filter = AssignmentFilter {
                role_id: Some(self.record.id),
                ..AssignmentFilter::default()
            };
            let rows = service
                .role_assignments(&viewer, workspace_id, &filter, after_id, limit + 1)
                .await?;
            Ok::<_, AppError>(connection(
                rows,
                limit,
                after_id.is_some(),
                "assignments",
                |a| json!(a.id),
                AssignmentNode,
            ))
        }
        .await
        .extend()
    }

    /// Number of live assignments in the workspace.
    async fn assignment_count(&self, ctx: &Context<'_>) -> async_graphql::Result<i32> {
        async {
            let Some(workspace_id) = self.workspace_id else {
                return Ok(0);
            };
            let viewer = current_viewer(ctx).await?;
            let service = access_service(ctx)?;
            service
                .require(
                    &viewer,
                    ROLES_VIEW,
                    crate::permissions::Scope::Workspace(workspace_id),
                )
                .await?;
            Ok::<_, AppError>(int(service
                .assignment_count(self.record.id, workspace_id)
                .await?))
        }
        .await
        .extend()
    }

    async fn created_at(&self) -> DateTime<Utc> {
        self.record.created_at
    }

    async fn updated_at(&self) -> DateTime<Utc> {
        self.record.updated_at
    }

    async fn version(&self) -> i32 {
        self.record.version
    }
}

/// A role granted to a principal at a scope.
pub struct AssignmentNode(pub AssignmentRecord);

#[Object(name = "RoleAssignment")]
impl AssignmentNode {
    async fn id(&self) -> ID {
        ID(self.0.id.to_string())
    }

    async fn role(&self, ctx: &Context<'_>) -> async_graphql::Result<RoleNode> {
        async {
            let service = access_service(ctx)?;
            let role = repo::find_role(service.db, self.0.role_id)
                .await?
                .ok_or_else(|| AppError::NotFound("Role not found.".into()))?;
            Ok::<_, AppError>(RoleNode::new(role, Some(self.0.workspace_id)))
        }
        .await
        .extend()
    }

    async fn principal(&self, ctx: &Context<'_>) -> async_graphql::Result<PrincipalNode> {
        async { principal_node(&access_service(ctx)?, &self.0.principal()).await }
            .await
            .extend()
    }

    async fn scope(&self, ctx: &Context<'_>) -> async_graphql::Result<ScopeNode> {
        async {
            scope_node(
                &access_service(ctx)?,
                self.0.scope_key(),
                self.0.resource_type.as_deref(),
                None,
            )
            .await
        }
        .await
        .extend()
    }

    async fn granted_by(&self, ctx: &Context<'_>) -> async_graphql::Result<Option<User>> {
        async {
            let service = access_service(ctx)?;
            match &self.0.granted_by {
                Some(id) => Ok::<_, AppError>(Some(load_user(&service, id).await?)),
                None => Ok(None),
            }
        }
        .await
        .extend()
    }

    async fn granted_at(&self) -> DateTime<Utc> {
        self.0.granted_at
    }

    async fn expires_at(&self) -> Option<DateTime<Utc>> {
        self.0.expires_at
    }

    async fn note(&self) -> Option<&str> {
        self.0.note.as_deref()
    }

    /// Set once revoked or expired (listed with `includeExpired`).
    async fn revoked_at(&self) -> Option<DateTime<Utc>> {
        self.0.revoked_at
    }

    /// manual, expired, principal_deleted, scope_deleted, role_deleted or
    /// member_removed.
    async fn revoke_reason(&self) -> Option<&str> {
        self.0.revoke_reason.as_deref()
    }
}

// ------------------------------------------------------------------ groups

/// A group or a team.
pub struct GroupNode(pub GroupRecord);

#[Object(name = "Group")]
impl GroupNode {
    async fn id(&self) -> ID {
        ID(self.0.id.to_string())
    }

    async fn kind(&self) -> GroupKind {
        self.0.kind
    }

    async fn name(&self) -> &str {
        &self.0.name
    }

    /// Mention handle, without the `@`.
    async fn handle(&self) -> &str {
        &self.0.handle
    }

    async fn description(&self) -> &str {
        &self.0.description
    }

    async fn icon(&self) -> Option<&str> {
        self.0.icon.as_deref()
    }

    async fn color(&self) -> Option<&str> {
        self.0.color.as_deref()
    }

    async fn members(
        &self,
        ctx: &Context<'_>,
        first: Option<i32>,
        after: Option<String>,
    ) -> async_graphql::Result<Connection<String, GroupMemberNode>> {
        async {
            let service = access_service(ctx)?;
            let limit = page_size(first)?;
            let after_user: Option<String> = decode_cursor("group_members", after.as_deref())?;
            let has_previous = after_user.is_some();
            let rows = service
                .group_members(self.0.id, after_user, limit + 1)
                .await?;
            Ok::<_, AppError>(connection(
                rows,
                limit,
                has_previous,
                "group_members",
                |m| json!(m.user_id),
                GroupMemberNode,
            ))
        }
        .await
        .extend()
    }

    async fn member_count(&self, ctx: &Context<'_>) -> async_graphql::Result<i32> {
        async {
            Ok::<_, AppError>(int(access_service(ctx)?
                .group_member_count(self.0.id)
                .await?))
        }
        .await
        .extend()
    }

    async fn created_at(&self) -> DateTime<Utc> {
        self.0.created_at
    }

    async fn version(&self) -> i32 {
        self.0.version
    }
}

/// A member of a group or team.
pub struct GroupMemberNode(pub GroupMemberRecord);

#[Object(name = "GroupMember")]
impl GroupMemberNode {
    async fn user(&self, ctx: &Context<'_>) -> async_graphql::Result<User> {
        async { load_user(&access_service(ctx)?, &self.0.user_id).await }
            .await
            .extend()
    }

    async fn is_lead(&self) -> bool {
        self.0.is_lead
    }

    async fn added_at(&self) -> DateTime<Utc> {
        self.0.added_at
    }
}

// ------------------------------------------------------------ organisation

/// A department of the organisation.
pub struct DepartmentNode(pub DepartmentRecord);

#[Object(name = "Department")]
impl DepartmentNode {
    async fn id(&self) -> ID {
        ID(self.0.id.to_string())
    }

    async fn name(&self) -> &str {
        &self.0.name
    }

    async fn code(&self) -> Option<&str> {
        self.0.code.as_deref()
    }

    async fn description(&self) -> &str {
        &self.0.description
    }

    async fn parent(&self, ctx: &Context<'_>) -> async_graphql::Result<Option<DepartmentNode>> {
        async {
            let Some(parent_id) = self.0.parent_id else {
                return Ok(None);
            };
            let service = access_service(ctx)?;
            Ok::<_, AppError>(
                repo::find_department(service.db, parent_id)
                    .await?
                    .map(DepartmentNode),
            )
        }
        .await
        .extend()
    }

    async fn children(&self, ctx: &Context<'_>) -> async_graphql::Result<Vec<DepartmentNode>> {
        async {
            let children = access_service(ctx)?.child_departments(self.0.id).await?;
            Ok::<_, AppError>(children.into_iter().map(DepartmentNode).collect())
        }
        .await
        .extend()
    }

    async fn head_position(
        &self,
        ctx: &Context<'_>,
    ) -> async_graphql::Result<Option<PositionNode>> {
        async {
            let Some(position_id) = self.0.head_position_id else {
                return Ok(None);
            };
            let service = access_service(ctx)?;
            Ok::<_, AppError>(
                repo::find_position(service.db, position_id)
                    .await?
                    .map(PositionNode),
            )
        }
        .await
        .extend()
    }

    async fn positions(&self, ctx: &Context<'_>) -> async_graphql::Result<Vec<PositionNode>> {
        async {
            let positions = access_service(ctx)?.department_positions(self.0.id).await?;
            Ok::<_, AppError>(positions.into_iter().map(PositionNode).collect())
        }
        .await
        .extend()
    }

    /// People holding a position here or in a sub-department, now.
    async fn headcount(&self, ctx: &Context<'_>) -> async_graphql::Result<i32> {
        async { Ok::<_, AppError>(int(access_service(ctx)?.headcount(self.0.id).await?)) }
            .await
            .extend()
    }

    async fn version(&self) -> i32 {
        self.0.version
    }
}

/// A job position.
pub struct PositionNode(pub PositionRecord);

#[Object(name = "Position")]
impl PositionNode {
    async fn id(&self) -> ID {
        ID(self.0.id.to_string())
    }

    async fn title(&self) -> &str {
        &self.0.title
    }

    async fn code(&self) -> Option<&str> {
        self.0.code.as_deref()
    }

    async fn description(&self) -> &str {
        &self.0.description
    }

    async fn department(&self, ctx: &Context<'_>) -> async_graphql::Result<DepartmentNode> {
        async {
            let service = access_service(ctx)?;
            let department = repo::find_department(service.db, self.0.department_id)
                .await?
                .ok_or_else(|| AppError::NotFound("Department not found.".into()))?;
            Ok::<_, AppError>(DepartmentNode(department))
        }
        .await
        .extend()
    }

    async fn reports_to(&self, ctx: &Context<'_>) -> async_graphql::Result<Option<PositionNode>> {
        async {
            let Some(manager_id) = self.0.reports_to_position_id else {
                return Ok(None);
            };
            let service = access_service(ctx)?;
            Ok::<_, AppError>(
                repo::find_position(service.db, manager_id)
                    .await?
                    .map(PositionNode),
            )
        }
        .await
        .extend()
    }

    async fn direct_reports(&self, ctx: &Context<'_>) -> async_graphql::Result<Vec<PositionNode>> {
        async {
            let reports = access_service(ctx)?.direct_reports(self.0.id).await?;
            Ok::<_, AppError>(reports.into_iter().map(PositionNode).collect())
        }
        .await
        .extend()
    }

    /// At most this many people at a time; null = unlimited.
    async fn max_holders(&self) -> Option<i32> {
        self.0.max_holders
    }

    /// Current holders (at the time of the request).
    async fn holders(&self, ctx: &Context<'_>) -> async_graphql::Result<Vec<HolderNode>> {
        async {
            let holders = access_service(ctx)?.current_holders(self.0.id).await?;
            Ok::<_, AppError>(holders.into_iter().map(HolderNode).collect())
        }
        .await
        .extend()
    }

    /// Past, current and future holdings, newest first.
    async fn holdings(
        &self,
        ctx: &Context<'_>,
        first: Option<i32>,
        after: Option<String>,
    ) -> async_graphql::Result<Connection<String, HolderNode>> {
        async {
            let service = access_service(ctx)?;
            let limit = page_size(first)?;
            let after_key: Option<(DateTime<Utc>, Uuid)> =
                decode_cursor("holdings", after.as_deref())?;
            let rows = service.holdings(self.0.id, after_key, limit + 1).await?;
            Ok::<_, AppError>(connection(
                rows,
                limit,
                after_key.is_some(),
                "holdings",
                |h| json!([h.starts_at, h.id]),
                HolderNode,
            ))
        }
        .await
        .extend()
    }

    /// Roles granted to the position itself.
    async fn role_assignments(
        &self,
        ctx: &Context<'_>,
    ) -> async_graphql::Result<Vec<AssignmentNode>> {
        async {
            let service = access_service(ctx)?;
            let assignments = service
                .assignments_of_principal(self.0.workspace_id, &PrincipalRef::Position(self.0.id))
                .await?;
            Ok::<_, AppError>(assignments.into_iter().map(AssignmentNode).collect())
        }
        .await
        .extend()
    }

    async fn is_vacant(&self, ctx: &Context<'_>) -> async_graphql::Result<bool> {
        async {
            Ok::<_, AppError>(
                access_service(ctx)?
                    .current_holders(self.0.id)
                    .await?
                    .is_empty(),
            )
        }
        .await
        .extend()
    }

    async fn version(&self) -> i32 {
        self.0.version
    }
}

/// Someone holding a position over a period.
pub struct HolderNode(pub HolderRecord);

#[Object(name = "PositionHolder")]
impl HolderNode {
    async fn id(&self) -> ID {
        ID(self.0.id.to_string())
    }

    async fn position(&self, ctx: &Context<'_>) -> async_graphql::Result<PositionNode> {
        async {
            let service = access_service(ctx)?;
            let position = repo::find_position(service.db, self.0.position_id)
                .await?
                .ok_or_else(|| AppError::NotFound("Position not found.".into()))?;
            Ok::<_, AppError>(PositionNode(position))
        }
        .await
        .extend()
    }

    async fn user(&self, ctx: &Context<'_>) -> async_graphql::Result<User> {
        async { load_user(&access_service(ctx)?, &self.0.user_id).await }
            .await
            .extend()
    }

    async fn is_primary(&self) -> bool {
        self.0.is_primary
    }

    async fn starts_at(&self) -> DateTime<Utc> {
        self.0.starts_at
    }

    async fn ends_at(&self) -> Option<DateTime<Utc>> {
        self.0.ends_at
    }

    async fn end_reason(&self) -> Option<&str> {
        self.0.end_reason.as_deref()
    }
}

// ------------------------------------------------------------ explanations

/// One grant that gives (or would give) a permission.
pub struct AccessPathNode {
    pub path: AccessPath,
    pub workspace_id: Uuid,
}

#[Object(name = "AccessPath")]
impl AccessPathNode {
    async fn source(&self) -> GrantSource {
        self.path.grant.source
    }

    /// The role: a workspace role, a membership role or an assigned role.
    async fn role(&self, ctx: &Context<'_>) -> async_graphql::Result<RoleNode> {
        async {
            let service = access_service(ctx)?;
            let role = match self.path.grant.role_id {
                Some(role_id) => repo::find_role(service.db, role_id).await?,
                None => repo::find_system_role(service.db, &self.path.grant.role_key).await?,
            }
            .ok_or_else(|| AppError::NotFound("Role not found.".into()))?;
            Ok::<_, AppError>(RoleNode::new(role, Some(self.workspace_id)))
        }
        .await
        .extend()
    }

    /// Where the role is granted.
    async fn granted_at(&self, ctx: &Context<'_>) -> async_graphql::Result<ScopeNode> {
        async {
            scope_node(
                &access_service(ctx)?,
                self.path.grant.scope,
                self.path.grant.resource_type.as_deref(),
                None,
            )
            .await
        }
        .await
        .extend()
    }

    async fn principal(&self, ctx: &Context<'_>) -> async_graphql::Result<PrincipalNode> {
        async { principal_node(&access_service(ctx)?, &self.path.grant.principal).await }
            .await
            .extend()
    }

    /// How the person is reached from the principal, nearest first.
    async fn via(&self, ctx: &Context<'_>) -> async_graphql::Result<Vec<ViaStep>> {
        async { via_steps(&access_service(ctx)?, &self.path.grant.via).await }
            .await
            .extend()
    }

    async fn assignment(&self, ctx: &Context<'_>) -> async_graphql::Result<Option<AssignmentNode>> {
        async {
            let Some(assignment_id) = self.path.grant.assignment_id else {
                return Ok(None);
            };
            let service = access_service(ctx)?;
            Ok::<_, AppError>(
                repo::find_assignment(service.db, self.workspace_id, assignment_id)
                    .await?
                    .map(AssignmentNode),
            )
        }
        .await
        .extend()
    }

    /// The grant exists but the privacy rule discards it here.
    async fn blocked_by_privacy(&self) -> bool {
        self.path.blocked_by_privacy
    }
}

/// Why someone has (or lacks) a permission at a scope.
pub struct AccessExplanationNode(pub AccessExplanation);

#[Object(name = "AccessExplanation")]
impl AccessExplanationNode {
    async fn user(&self, ctx: &Context<'_>) -> async_graphql::Result<User> {
        async { load_user(&access_service(ctx)?, &self.0.user_id).await }
            .await
            .extend()
    }

    async fn permission(&self) -> PermissionInfo {
        PermissionInfo::of(self.0.permission)
    }

    async fn scope(&self, ctx: &Context<'_>) -> async_graphql::Result<ScopeNode> {
        async {
            let scope = self.0.scope;
            let key = ScopeKey::new(scope.scope_type(), scope.id());
            let is_private = self.0.chain.first().map(|entry| entry.is_private);
            scope_node(
                &access_service(ctx)?,
                key,
                scope.resource_type(),
                is_private,
            )
            .await
        }
        .await
        .extend()
    }

    async fn allowed(&self) -> bool {
        self.0.allowed()
    }

    async fn decision(&self) -> AccessDecision {
        self.0.decision
    }

    /// The scope then its ancestors, with privacy flags.
    async fn scope_chain(&self, ctx: &Context<'_>) -> async_graphql::Result<Vec<ScopeNode>> {
        async { chain_nodes(&access_service(ctx)?, &self.0.chain).await }
            .await
            .extend()
    }

    async fn paths(&self) -> Vec<AccessPathNode> {
        self.0
            .paths
            .iter()
            .cloned()
            .map(|path| AccessPathNode {
                path,
                workspace_id: self.0.workspace_id,
            })
            .collect()
    }

    /// Roles that would grant the permission here.
    async fn candidate_roles(&self) -> Vec<RoleNode> {
        self.0
            .candidate_roles
            .iter()
            .cloned()
            .map(|role| RoleNode::new(role, Some(self.0.workspace_id)))
            .collect()
    }

    /// People who can grant access at the nearest scope.
    async fn can_grant(&self, ctx: &Context<'_>) -> async_graphql::Result<Vec<User>> {
        async { load_users(&access_service(ctx)?, &self.0.can_grant_user_ids).await }
            .await
            .extend()
    }
}

/// A permission held at a scope, with the grants giving it.
pub struct EffectivePermissionNode {
    pub item: EffectivePermission,
    pub workspace_id: Uuid,
}

#[Object(name = "EffectivePermission")]
impl EffectivePermissionNode {
    async fn name(&self) -> &str {
        self.item.permission.name()
    }

    async fn paths(&self) -> Vec<AccessPathNode> {
        self.item
            .paths
            .iter()
            .cloned()
            .map(|path| AccessPathNode {
                path,
                workspace_id: self.workspace_id,
            })
            .collect()
    }
}

// --------------------------------------------------------------- audit log

/// One access audit entry.
pub struct AuditEntryNode(pub AuditRecord);

#[Object(name = "AuditEntry")]
impl AuditEntryNode {
    async fn id(&self) -> ID {
        ID(self.0.id.to_string())
    }

    async fn occurred_at(&self) -> DateTime<Utc> {
        self.0.occurred_at
    }

    /// Who made the change; null for the system (expiry, scheduled holding).
    async fn actor(&self, ctx: &Context<'_>) -> async_graphql::Result<Option<User>> {
        async {
            match &self.0.actor_user_id {
                Some(id) => Ok::<_, AppError>(Some(load_user(&access_service(ctx)?, id).await?)),
                None => Ok(None),
            }
        }
        .await
        .extend()
    }

    /// `assignment.granted`, `position.holder_started`, `derived.revoked`...
    async fn action(&self) -> &str {
        &self.0.action
    }

    /// The person whose access changed, when there is exactly one.
    async fn target_user(&self, ctx: &Context<'_>) -> async_graphql::Result<Option<User>> {
        async {
            match &self.0.target_user_id {
                Some(id) => Ok::<_, AppError>(Some(load_user(&access_service(ctx)?, id).await?)),
                None => Ok(None),
            }
        }
        .await
        .extend()
    }

    /// Kept even after the role is deleted.
    async fn role_key(&self) -> Option<&str> {
        self.0.role_key.as_deref()
    }

    async fn role(&self, ctx: &Context<'_>) -> async_graphql::Result<Option<RoleNode>> {
        async {
            let Some(role_id) = self.0.role_id else {
                return Ok(None);
            };
            let service = access_service(ctx)?;
            Ok::<_, AppError>(
                repo::find_role(service.db, role_id)
                    .await?
                    .map(|role| RoleNode::new(role, Some(self.0.workspace_id))),
            )
        }
        .await
        .extend()
    }

    async fn principal_type(&self) -> Option<PrincipalType> {
        self.0.principal_type
    }

    async fn principal(&self, ctx: &Context<'_>) -> async_graphql::Result<Option<PrincipalNode>> {
        async {
            let Some(principal) = self.0.principal() else {
                return Ok(None);
            };
            Ok::<_, AppError>(principal_node(&access_service(ctx)?, &principal).await.ok())
        }
        .await
        .extend()
    }

    async fn scope(&self, ctx: &Context<'_>) -> async_graphql::Result<Option<ScopeNode>> {
        async {
            let (Some(scope_type), Some(scope_id)) = (self.0.scope_type, self.0.scope_id) else {
                return Ok(None);
            };
            let key = ScopeKey::new(scope_type, scope_id);
            Ok::<_, AppError>(Some(
                scope_node(
                    &access_service(ctx)?,
                    key,
                    self.0.resource_type.as_deref(),
                    None,
                )
                .await?,
            ))
        }
        .await
        .extend()
    }

    /// The group, position and department the change went through.
    async fn via(&self, ctx: &Context<'_>) -> async_graphql::Result<Vec<ViaStep>> {
        async {
            let via: Vec<PrincipalRef> = [
                self.0.via_group_id.map(PrincipalRef::Group),
                self.0.via_position_id.map(PrincipalRef::Position),
                self.0.via_department_id.map(PrincipalRef::Department),
            ]
            .into_iter()
            .flatten()
            .collect();
            via_steps(&access_service(ctx)?, &via).await
        }
        .await
        .extend()
    }

    /// Before/after values, permission diffs, reason, expiry...
    async fn details(&self) -> Json<serde_json::Value> {
        Json(self.0.details.clone())
    }
}

// ----------------------------------------------------------------- preview

/// What an edit of a role's permissions would change.
pub struct RoleChangePreviewNode(pub RoleChangePreview);

#[Object(name = "RoleChangePreview")]
impl RoleChangePreviewNode {
    async fn added(&self) -> &[&'static str] {
        &self.0.added
    }

    async fn removed(&self) -> &[&'static str] {
        &self.0.removed
    }

    async fn affected_assignments(&self) -> i32 {
        int(self.0.affected_assignments)
    }

    /// Distinct users whose effective permissions change somewhere.
    async fn affected_users(&self) -> i32 {
        int(self.0.affected_users)
    }

    async fn sample_users(&self, ctx: &Context<'_>) -> async_graphql::Result<Vec<User>> {
        async { load_users(&access_service(ctx)?, &self.0.sample_user_ids).await }
            .await
            .extend()
    }
}
