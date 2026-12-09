//! What chat tells the access engine (spec 01, 7.2 and 7.3; spec 03,
//! section 6):
//!
//! - conversations are resources of type `channel`: chain
//!   `channel -> team (if any) -> workspace`, private when the kind is
//!   `private`, `dm` or `group_dm` ([`ChannelResolver`]);
//! - `channel_members.role` rows act as the implicit `channel_admin` and
//!   `channel_member` roles on the channel ([`ChannelMembership`]);
//! - a team that still owns live channels cannot be deleted
//!   ([`ChannelsInTeam`]).
//!
//! [`register`] adds all of them to a [`ScopeRegistry`] at startup.

use std::sync::Arc;

use futures_util::future::BoxFuture;
use sqlx::PgPool;
use uuid::Uuid;

use super::{
    model::{ChannelKind, ChannelRole},
    permissions::CHANNEL_VIEW,
};
use crate::{
    AppError,
    permissions::Permission,
    rbac::{
        ScopeKey, ScopeType,
        scopes::{
            ChainEntry, MembershipGrant, MembershipProvider, ResolvedScope, ScopeRegistry,
            ScopeResolver, TeamContentCheck,
        },
        system_roles,
    },
};

/// Resource type of conversations in `Scope::Resource` and
/// `role_assignments`.
pub const CHANNEL_RESOURCE: &str = "channel";

/// Registers chat's resolver, membership provider and team content check.
pub fn register(registry: &mut ScopeRegistry) {
    registry.register_resolver(Arc::new(ChannelResolver));
    registry.register_membership(Arc::new(ChannelMembership));
    registry.register_team_content(Arc::new(ChannelsInTeam));
}

/// The implicit system role of a channel membership row.
pub fn membership_role_key(role: ChannelRole) -> &'static str {
    match role {
        ChannelRole::Admin => system_roles::CHANNEL_ADMIN.key,
        ChannelRole::Member => system_roles::CHANNEL_MEMBER.key,
    }
}

/// Conversations as `Scope::Resource { resource_type: "channel" }`. Deleted
/// conversations do not resolve (checks on them answer "not found").
struct ChannelResolver;

impl ScopeResolver for ChannelResolver {
    fn scope_type(&self) -> ScopeType {
        ScopeType::Resource
    }

    fn resource_type(&self) -> &'static str {
        CHANNEL_RESOURCE
    }

    fn view_permission(&self) -> Permission {
        CHANNEL_VIEW
    }

    fn resolve<'a>(
        &'a self,
        db: &'a PgPool,
        id: Uuid,
    ) -> BoxFuture<'a, Result<Option<ResolvedScope>, AppError>> {
        Box::pin(async move {
            let row: Option<(Uuid, Option<Uuid>, ChannelKind)> = sqlx::query_as(
                "SELECT workspace_id, team_id, kind FROM channels
                  WHERE id = $1 AND deleted_at IS NULL",
            )
            .bind(id)
            .fetch_optional(db)
            .await?;
            Ok(row.map(|(workspace_id, team_id, kind)| {
                let mut chain = vec![ChainEntry {
                    key: ScopeKey::new(ScopeType::Resource, id),
                    resource_type: Some(CHANNEL_RESOURCE),
                    // Private channels, DMs and group DMs (spec 03).
                    is_private: kind.is_private(),
                }];
                if let Some(team_id) = team_id {
                    chain.push(ChainEntry {
                        key: ScopeKey::new(ScopeType::Team, team_id),
                        resource_type: None,
                        is_private: false,
                    });
                }
                chain.push(ChainEntry {
                    key: ScopeKey::workspace(workspace_id),
                    resource_type: None,
                    is_private: false,
                });
                ResolvedScope {
                    workspace_id,
                    chain,
                }
            }))
        })
    }

    fn label<'a>(
        &'a self,
        db: &'a PgPool,
        id: Uuid,
    ) -> BoxFuture<'a, Result<Option<String>, AppError>> {
        Box::pin(async move {
            // DMs have no name: label them by kind rather than by people.
            Ok(sqlx::query_scalar(
                "SELECT coalesce('#' || name, replace(kind::text, '_', ' ')) FROM channels
                  WHERE id = $1",
            )
            .bind(id)
            .fetch_optional(db)
            .await?)
        })
    }
}

/// `channel_members.role` as implicit roles on the channel.
struct ChannelMembership;

impl MembershipProvider for ChannelMembership {
    fn name(&self) -> &'static str {
        "channel"
    }

    fn roles_of<'a>(
        &'a self,
        db: &'a PgPool,
        workspace_id: Uuid,
        user_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<MembershipGrant>, AppError>> {
        Box::pin(async move {
            let rows: Vec<(Uuid, ChannelRole)> = sqlx::query_as(
                "SELECT cm.channel_id, cm.role
                   FROM channel_members cm
                   JOIN channels c ON c.id = cm.channel_id AND c.deleted_at IS NULL
                  WHERE cm.workspace_id = $1 AND cm.user_id = $2",
            )
            .bind(workspace_id)
            .bind(user_id)
            .fetch_all(db)
            .await?;
            Ok(rows
                .into_iter()
                .map(|(channel_id, role)| MembershipGrant {
                    scope: ScopeKey::new(ScopeType::Resource, channel_id),
                    resource_type: Some(CHANNEL_RESOURCE),
                    role_key: membership_role_key(role),
                    via_group_id: None,
                })
                .collect())
        })
    }
}

/// Live channels owned by a team.
struct ChannelsInTeam;

impl TeamContentCheck for ChannelsInTeam {
    fn items_in_team<'a>(
        &'a self,
        db: &'a PgPool,
        team_id: Uuid,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            Ok(sqlx::query_scalar(
                "SELECT count(*) FROM channels WHERE team_id = $1 AND deleted_at IS NULL",
            )
            .bind(team_id)
            .fetch_one(db)
            .await?)
        })
    }
}
