//! GraphQL object types. Each wraps a domain record and exposes it with
//! GraphQL naming (camelCase fields, `ID` for identifiers).

use async_graphql::{ComplexObject, Context, ID, Json, ResultExt, SimpleObject};
use chrono::{DateTime, Utc};

use super::{app_state, current_viewer, workspace_service};
use crate::{
    auth::display_name_for,
    events::DomainEvent,
    permissions::WorkspaceRole,
    workspaces::{MemberRecord, MembershipRecord, WorkspaceRecord, list_memberships},
};

/// The signed-in user.
pub struct ViewerNode(pub crate::auth::Viewer);

#[async_graphql::Object(name = "Viewer")]
impl ViewerNode {
    /// FusionAuth user id.
    async fn id(&self) -> ID {
        ID(self.0.user_id.clone())
    }

    async fn email(&self) -> Option<&str> {
        self.0.email.as_deref()
    }

    /// Name to show in the interface.
    async fn display_name(&self) -> &str {
        &self.0.display_name
    }

    /// Platform-wide roles from FusionAuth (e.g. `admin`, `user`), not
    /// workspace roles.
    async fn roles(&self) -> &[String] {
        &self.0.roles
    }

    /// Workspaces the viewer belongs to, with their role in each.
    async fn workspaces(&self, ctx: &Context<'_>) -> async_graphql::Result<Vec<ViewerWorkspace>> {
        async {
            let service = workspace_service(app_state(ctx))?;
            let memberships = list_memberships(service.db, &self.0.user_id).await?;
            Ok::<_, crate::AppError>(memberships.into_iter().map(ViewerWorkspace::from).collect())
        }
        .await
        .extend()
    }
}

/// A workspace in the viewer's list, with the viewer's role in it.
#[derive(SimpleObject)]
pub struct ViewerWorkspace {
    pub id: ID,
    pub name: String,
    pub slug: String,
    /// The viewer's role in this workspace.
    pub role: WorkspaceRole,
}

impl From<MembershipRecord> for ViewerWorkspace {
    fn from(record: MembershipRecord) -> Self {
        Self {
            id: ID(record.id.to_string()),
            name: record.name,
            slug: record.slug,
            role: record.role,
        }
    }
}

/// A Lokkstep user as shown to other members.
#[derive(SimpleObject)]
pub struct User {
    pub id: ID,
    pub email: Option<String>,
    pub display_name: String,
}

/// A workspace: the container every module's data belongs to.
#[derive(SimpleObject)]
#[graphql(complex)]
pub struct Workspace {
    pub id: ID,
    pub name: String,
    /// Unique, URL-safe, unchanged by renames.
    pub slug: String,
    pub created_at: DateTime<Utc>,
    #[graphql(skip)]
    pub record_id: uuid::Uuid,
}

#[ComplexObject]
impl Workspace {
    /// Members with their roles: owners first, then admins, then members.
    async fn members(&self, ctx: &Context<'_>) -> async_graphql::Result<Vec<WorkspaceMember>> {
        async {
            let viewer = current_viewer(ctx).await?;
            let members = workspace_service(app_state(ctx))?
                .members(&viewer, self.record_id)
                .await?;
            Ok::<_, crate::AppError>(members.into_iter().map(WorkspaceMember::from).collect())
        }
        .await
        .extend()
    }
}

impl From<WorkspaceRecord> for Workspace {
    fn from(record: WorkspaceRecord) -> Self {
        Self {
            id: ID(record.id.to_string()),
            name: record.name,
            slug: record.slug,
            created_at: record.created_at,
            record_id: record.id,
        }
    }
}

/// One member of a workspace.
#[derive(SimpleObject)]
pub struct WorkspaceMember {
    pub user: User,
    pub role: WorkspaceRole,
    pub joined_at: DateTime<Utc>,
}

impl From<MemberRecord> for WorkspaceMember {
    fn from(record: MemberRecord) -> Self {
        let display_name = display_name_for(
            record.display_name.as_deref(),
            record.email.as_deref(),
            &record.user_id,
        );
        Self {
            user: User {
                id: ID(record.user_id),
                email: record.email,
                display_name,
            },
            role: record.role,
            joined_at: record.joined_at,
        }
    }
}

/// Something that happened in a workspace, pushed in real time.
#[derive(SimpleObject)]
pub struct WorkspaceEvent {
    /// Event id (UUID v7, time-ordered).
    pub id: ID,
    pub workspace_id: Option<ID>,
    /// `workspace.created`, `workspace.renamed`, `member.role_updated` or
    /// `member.removed`; more kinds come with new modules.
    pub kind: String,
    /// Event details (camelCase JSON, shape depends on `kind`).
    pub payload: Json<serde_json::Value>,
    pub created_at: DateTime<Utc>,
}

impl From<&DomainEvent> for WorkspaceEvent {
    fn from(event: &DomainEvent) -> Self {
        Self {
            id: ID(event.id.to_string()),
            workspace_id: event.workspace_id.map(|id| ID(id.to_string())),
            kind: event.kind.clone(),
            payload: Json(event.payload.clone()),
            created_at: event.created_at,
        }
    }
}
