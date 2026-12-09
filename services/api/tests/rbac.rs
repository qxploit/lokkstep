//! Access control integration tests: real Postgres, GraphQL through the
//! router, in-memory signing key.
//!
//! They run only when `DATABASE_URL` is set and print a skip notice
//! otherwise. Every test creates its own users (`itest-<uuid>`) and
//! workspaces and deletes them at the end (the access tables cascade from
//! the workspace), so they can run in parallel against a dev database.

mod support;

use std::time::Duration;

use async_graphql::Request as GraphQLRequest;
use futures_util::StreamExt;
use lokkstep_api::{
    AppState,
    auth::AuthSession,
    db,
    events::EventBroker,
    graphql,
    rbac::{RbacAuthorizer, sweeper},
    routes,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::*;
use uuid::Uuid;

/// Connects and migrates, or returns `None` (test skipped) without DATABASE_URL.
async fn test_pool() -> Option<PgPool> {
    let Ok(url) = std::env::var("DATABASE_URL") else {
        eprintln!("DATABASE_URL not set: skipping database test");
        return None;
    };
    let pool = db::connect_lazy(&url).expect("valid DATABASE_URL");
    db::run_migrations(&pool).await.expect("migrations");
    Some(pool)
}

/// Users of one test; everything they created is removed by `cleanup`.
struct World {
    pool: PgPool,
    app: axum::Router,
    state: AppState,
    ids: Vec<String>,
}

/// One signed-in test user.
struct Person {
    id: String,
    token: String,
}

impl World {
    async fn new(pool: &PgPool) -> Self {
        let state = state_with_auth(Some(pool.clone()));
        Self {
            pool: pool.clone(),
            app: routes::app(state.clone()),
            state,
            ids: Vec::new(),
        }
    }

    /// A new user, signed in once (so their `users` row exists).
    async fn person(&mut self, name: &str) -> Person {
        let id = format!("itest-{}", Uuid::new_v4());
        self.ids.push(id.clone());
        let token = token_for(&id, &format!("{name}@itest.local"));
        let body = self.gql(&token, "{ viewer { id } }", json!({})).await;
        assert_eq!(body["data"]["viewer"]["id"], id.as_str(), "{body}");
        Person { id, token }
    }

    async fn gql(&self, token: &str, query: &str, variables: Value) -> Value {
        graphql(&self.app, Some(token), query, variables).await
    }

    /// Runs a document that must succeed and returns its `data`.
    async fn ok(&self, who: &Person, query: &str, variables: Value) -> Value {
        let body = self.gql(&who.token, query, variables).await;
        assert!(body["errors"].is_null(), "unexpected errors: {body}");
        body["data"].clone()
    }

    /// Runs a document that must fail and returns its error code.
    async fn code(&self, who: &Person, query: &str, variables: Value) -> String {
        let body = self.gql(&who.token, query, variables).await;
        error_code(&body)
            .unwrap_or_else(|| panic!("expected an error: {body}"))
            .to_string()
    }

    /// A workspace owned by `owner`, with the others added as `role`.
    async fn workspace(&self, owner: &Person, members: &[(&Person, &str)]) -> String {
        let data = self
            .ok(
                owner,
                "mutation { createWorkspace(name: \"Access\") { id } }",
                json!({}),
            )
            .await;
        let workspace_id = data["createWorkspace"]["id"].as_str().unwrap().to_string();
        for (person, role) in members {
            sqlx::query(
                "INSERT INTO workspace_members (workspace_id, user_id, role)
                 VALUES ($1::uuid, $2, $3::workspace_role)",
            )
            .bind(&workspace_id)
            .bind(&person.id)
            .bind(role)
            .execute(&self.pool)
            .await
            .unwrap();
        }
        workspace_id
    }

    async fn cleanup(&self) {
        let workspaces: Vec<Uuid> =
            sqlx::query_scalar("SELECT id FROM workspaces WHERE created_by = ANY($1)")
                .bind(&self.ids)
                .fetch_all(&self.pool)
                .await
                .unwrap();
        sqlx::query("DELETE FROM domain_events WHERE workspace_id = ANY($1)")
            .bind(&workspaces)
            .execute(&self.pool)
            .await
            .unwrap();
        sqlx::query("DELETE FROM workspaces WHERE id = ANY($1)")
            .bind(&workspaces)
            .execute(&self.pool)
            .await
            .unwrap();
        sqlx::query("DELETE FROM users WHERE id = ANY($1)")
            .bind(&self.ids)
            .execute(&self.pool)
            .await
            .unwrap();
    }
}

const CREATE_ROLE: &str = "mutation($input: CreateRoleInput!) {
    createRole(input: $input) { id key permissions assignableScopeTypes isSystem version } }";
const GRANT: &str = "mutation($input: GrantRoleInput!) {
    grantRole(input: $input) { id expiresAt role { key } scope { type label } principal { __typename } } }";
const REVOKE: &str = "mutation($id: ID!) { revokeRoleAssignment(assignmentId: $id) }";
const AUDIT: &str =
    "query($ws: ID!) { auditLog(workspaceId: $ws, first: 5) { edges { node { action } } } }";
const MY_PERMISSIONS: &str =
    "query($ws: ID!) { myPermissions(scope: { type: WORKSPACE, id: $ws }) }";

fn grant_input(ws: &str, role_id: &str, principal_type: &str, principal_id: &str) -> Value {
    json!({ "input": {
        "workspaceId": ws,
        "roleId": role_id,
        "principals": [{ "type": principal_type, "id": principal_id }],
        "scope": { "type": "WORKSPACE", "id": ws },
    }})
}

/// An "Auditor" custom role (`audit:view`, which plain members lack).
async fn auditor_role(world: &World, owner: &Person, ws: &str) -> String {
    let data = world
        .ok(
            owner,
            CREATE_ROLE,
            json!({ "input": { "workspaceId": ws, "key": "auditor", "name": "Auditor", "permissions": ["audit:view"] } }),
        )
        .await;
    data["createRole"]["id"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn catalog_and_system_roles_are_synced() {
    let Some(pool) = test_pool().await else {
        return;
    };
    let mut world = World::new(&pool).await;
    let owner = world.person("owner").await;
    let ws = world.workspace(&owner, &[]).await;

    let data = world
        .ok(
            &owner,
            "{ permissionCatalog { name module sensitive crossesPrivate deprecated } }",
            json!({}),
        )
        .await;
    let catalog = data["permissionCatalog"].as_array().unwrap();
    let names: Vec<&str> = catalog.iter().filter_map(|p| p["name"].as_str()).collect();
    for name in [
        "workspace:view",
        "members:manage_owners",
        "roles:assign",
        "task:view",
        "bot:manage",
    ] {
        assert!(names.contains(&name), "{name} missing");
    }
    let audit = catalog.iter().find(|p| p["name"] == "audit:view").unwrap();
    assert_eq!(audit["sensitive"], true);
    assert_eq!(audit["crossesPrivate"], true);

    let data = world
        .ok(
            &owner,
            "query($ws: ID!) { roles(workspaceId: $ws) { key isSystem permissions } }",
            json!({ "ws": ws }),
        )
        .await;
    let keys: Vec<&str> = data["roles"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["key"].as_str())
        .collect();
    for key in [
        "owner",
        "admin",
        "member",
        "team_lead",
        "project_member",
        "channel_admin",
    ] {
        assert!(keys.contains(&key), "{key} missing");
    }
    world.cleanup().await;
}

#[tokio::test]
async fn custom_role_grant_and_revoke_apply_immediately() {
    let Some(pool) = test_pool().await else {
        return;
    };
    let mut world = World::new(&pool).await;
    let owner = world.person("owner").await;
    let member = world.person("member").await;
    let outsider = world.person("outsider").await;
    let ws = world.workspace(&owner, &[(&member, "member")]).await;

    // Members cannot manage roles; outsiders cannot even see the workspace.
    let input = json!({ "input": { "workspaceId": ws, "key": "auditor", "name": "Auditor", "permissions": ["audit:view"] } });
    assert_eq!(
        world.code(&member, CREATE_ROLE, input.clone()).await,
        "FORBIDDEN"
    );
    assert_eq!(world.code(&outsider, CREATE_ROLE, input).await, "NOT_FOUND");

    let role_id = auditor_role(&world, &owner, &ws).await;
    assert_eq!(
        world.code(&member, AUDIT, json!({ "ws": ws })).await,
        "FORBIDDEN"
    );
    let before = world.ok(&member, MY_PERMISSIONS, json!({ "ws": ws })).await;
    assert!(
        !before["myPermissions"]
            .as_array()
            .unwrap()
            .contains(&json!("audit:view"))
    );

    // Granted: allowed on the very next request (the cache epoch moved).
    let data = world
        .ok(
            &owner,
            GRANT,
            grant_input(&ws, &role_id, "USER", &member.id),
        )
        .await;
    let granted = &data["grantRole"][0];
    assert_eq!(granted["role"]["key"], "auditor");
    assert_eq!(granted["principal"]["__typename"], "User");
    assert_eq!(granted["scope"]["label"], "Access");
    let assignment_id = granted["id"].as_str().unwrap().to_string();
    world.ok(&member, AUDIT, json!({ "ws": ws })).await;
    let after = world.ok(&member, MY_PERMISSIONS, json!({ "ws": ws })).await;
    assert!(
        after["myPermissions"]
            .as_array()
            .unwrap()
            .contains(&json!("audit:view"))
    );

    // The same grant twice is a conflict.
    assert_eq!(
        world
            .code(
                &owner,
                GRANT,
                grant_input(&ws, &role_id, "USER", &member.id)
            )
            .await,
        "ASSIGNMENT_EXISTS"
    );
    // Revoked: denied on the very next request.
    world
        .ok(&owner, REVOKE, json!({ "id": assignment_id }))
        .await;
    assert_eq!(
        world.code(&member, AUDIT, json!({ "ws": ws })).await,
        "FORBIDDEN"
    );

    // Everything was audited and recorded as events.
    let data = world
        .ok(&owner, "query($ws: ID!) { auditLog(workspaceId: $ws) { edges { node { action roleKey targetUser { id } } } } }", json!({ "ws": ws }))
        .await;
    let actions: Vec<&str> = data["auditLog"]["edges"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["node"]["action"].as_str())
        .collect();
    assert_eq!(
        actions,
        vec!["assignment.revoked", "assignment.granted", "role.created"]
    );
    let kinds: Vec<String> = sqlx::query_scalar(
        "SELECT kind FROM domain_events WHERE workspace_id = $1::uuid AND kind LIKE 'authz.%' ORDER BY id",
    )
    .bind(&ws)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        kinds,
        vec![
            "authz.role.created",
            "authz.assignment.granted",
            "authz.assignment.revoked"
        ]
    );
    world.cleanup().await;
}

#[tokio::test]
async fn role_rules_have_stable_error_codes() {
    let Some(pool) = test_pool().await else {
        return;
    };
    let mut world = World::new(&pool).await;
    let owner = world.person("owner").await;
    let admin = world.person("admin").await;
    let member = world.person("member").await;
    let ws = world
        .workspace(&owner, &[(&admin, "admin"), (&member, "member")])
        .await;
    let create = |key: &str, permissions: Value| json!({ "input": { "workspaceId": ws, "key": key, "name": "Role", "permissions": permissions } });

    assert_eq!(
        world
            .code(&owner, CREATE_ROLE, create("owner", json!([])))
            .await,
        "ROLE_KEY_TAKEN"
    );
    assert_eq!(
        world
            .code(&owner, CREATE_ROLE, create("Bad-Key", json!([])))
            .await,
        "INVALID_ROLE_KEY"
    );
    assert_eq!(
        world
            .code(&owner, CREATE_ROLE, create("x_role", json!(["task:fly"])))
            .await,
        "UNKNOWN_PERMISSION"
    );
    // Admins do not hold members:manage_owners: they cannot hand it out.
    assert_eq!(
        world
            .code(
                &admin,
                CREATE_ROLE,
                create("owner_maker", json!(["members:manage_owners"]))
            )
            .await,
        "ESCALATION_DENIED"
    );
    // Owners are exempt.
    world
        .ok(
            &owner,
            CREATE_ROLE,
            create("owner_maker", json!(["members:manage_owners"])),
        )
        .await;
    let data = world
        .ok(
            &owner,
            CREATE_ROLE,
            create("owner_dup", json!(["audit:view"])),
        )
        .await;
    let role_id = data["createRole"]["id"].as_str().unwrap().to_string();
    assert_eq!(
        world
            .code(&owner, CREATE_ROLE, create("owner_dup", json!([])))
            .await,
        "ROLE_KEY_TAKEN"
    );

    // System roles are read-only.
    let system: String = sqlx::query_scalar(
        "SELECT id::text FROM roles WHERE workspace_id IS NULL AND key = 'project_lead'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let update =
        "mutation($input: UpdateRoleInput!) { updateRole(input: $input) { version permissions } }";
    assert_eq!(
        world
            .code(
                &owner,
                update,
                json!({ "input": { "roleId": system, "name": "Mine" } })
            )
            .await,
        "SYSTEM_ROLE_IMMUTABLE"
    );
    // Stale versions conflict; a good edit bumps the version.
    assert_eq!(
        world
            .code(
                &owner,
                update,
                json!({ "input": { "roleId": role_id, "expectedVersion": 7, "name": "X" } })
            )
            .await,
        "VERSION_CONFLICT"
    );
    let data = world
        .ok(&owner, update, json!({ "input": { "roleId": role_id, "expectedVersion": 1, "permissions": ["audit:view", "org:view"] } }))
        .await;
    assert_eq!(data["updateRole"]["version"], 2);
    assert_eq!(
        data["updateRole"]["permissions"],
        json!(["audit:view", "org:view"])
    );

    // Workspace roles are never granted; the scope and principal must exist.
    let member_role: String = sqlx::query_scalar(
        "SELECT id::text FROM roles WHERE workspace_id IS NULL AND key = 'member'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        world
            .code(
                &owner,
                GRANT,
                grant_input(&ws, &member_role, "USER", &member.id)
            )
            .await,
        "ROLE_SCOPE_MISMATCH"
    );
    assert_eq!(
        world
            .code(
                &owner,
                GRANT,
                grant_input(&ws, &role_id, "USER", "itest-nobody")
            )
            .await,
        "INVALID_PRINCIPAL"
    );
    let mut wrong_scope = grant_input(&ws, &role_id, "USER", &member.id);
    wrong_scope["input"]["scope"] = json!({ "type": "TEAM", "id": Uuid::now_v7() });
    assert_eq!(
        world.code(&owner, GRANT, wrong_scope).await,
        "INVALID_SCOPE"
    );
    let mut past = grant_input(&ws, &role_id, "USER", &member.id);
    past["input"]["expiresAt"] = json!("2020-01-01T00:00:00Z");
    assert_eq!(world.code(&owner, GRANT, past).await, "EXPIRY_IN_PAST");
    // Members lack roles:assign.
    assert_eq!(
        world
            .code(
                &member,
                GRANT,
                grant_input(&ws, &role_id, "USER", &member.id)
            )
            .await,
        "FORBIDDEN"
    );

    // A role in use is only deleted with revokeAssignments.
    world
        .ok(
            &owner,
            GRANT,
            grant_input(&ws, &role_id, "USER", &member.id),
        )
        .await;
    let delete = "mutation($id: ID!, $revoke: Boolean) { deleteRole(roleId: $id, revokeAssignments: $revoke) }";
    assert_eq!(
        world
            .code(&owner, delete, json!({ "id": role_id, "revoke": false }))
            .await,
        "ROLE_IN_USE"
    );
    let preview = world
        .ok(
            &owner,
            "query($input: RolePreviewInput!) { rolePreviewChange(input: $input) { added removed affectedAssignments affectedUsers } }",
            json!({ "input": { "roleId": role_id, "permissions": ["org:view", "groups:view"] } }),
        )
        .await;
    assert_eq!(
        preview["rolePreviewChange"],
        json!({ "added": ["groups:view"], "removed": ["audit:view"], "affectedAssignments": 1, "affectedUsers": 1 })
    );
    world
        .ok(&owner, delete, json!({ "id": role_id, "revoke": true }))
        .await;
    assert_eq!(
        world.code(&member, AUDIT, json!({ "ws": ws })).await,
        "FORBIDDEN"
    );
    world.cleanup().await;
}

const CREATE_GROUP: &str = "mutation($input: CreateGroupInput!) {
    createGroup(input: $input) { id kind handle memberCount members { edges { node { user { id } isLead } } } } }";

#[tokio::test]
async fn teams_grant_membership_roles_and_leads_manage_members() {
    let Some(pool) = test_pool().await else {
        return;
    };
    let mut world = World::new(&pool).await;
    let owner = world.person("owner").await;
    let lead = world.person("lead").await;
    let member = world.person("member").await;
    let newcomer = world.person("newcomer").await;
    let ws = world
        .workspace(
            &owner,
            &[
                (&lead, "member"),
                (&member, "member"),
                (&newcomer, "member"),
            ],
        )
        .await;

    let data = world
        .ok(
            &owner,
            CREATE_GROUP,
            json!({ "input": { "workspaceId": ws, "kind": "TEAM", "name": "Design", "handle": "@Design", "memberIds": [lead.id, member.id] } }),
        )
        .await;
    let team = data["createGroup"]["id"].as_str().unwrap().to_string();
    assert_eq!(data["createGroup"]["handle"], "design");
    assert_eq!(data["createGroup"]["memberCount"], 2);
    let duplicate = json!({ "input": { "workspaceId": ws, "kind": "GROUP", "name": "Other", "handle": "design" } });
    assert_eq!(
        world.code(&owner, CREATE_GROUP, duplicate).await,
        "GROUP_HANDLE_TAKEN"
    );

    let add = "mutation($g: ID!, $users: [ID!]!) { addGroupMembers(groupId: $g, userIds: $users) { memberCount } }";
    // Plain members cannot add people; leads can, on their team.
    assert_eq!(
        world
            .code(&member, add, json!({ "g": team, "users": [newcomer.id] }))
            .await,
        "FORBIDDEN"
    );
    let set_lead = "mutation($g: ID!, $u: ID!) { setGroupLead(groupId: $g, userId: $u, isLead: true) { isLead } }";
    assert_eq!(
        world
            .code(&member, set_lead, json!({ "g": team, "u": member.id }))
            .await,
        "FORBIDDEN"
    );
    world
        .ok(&owner, set_lead, json!({ "g": team, "u": lead.id }))
        .await;
    let data = world
        .ok(&lead, add, json!({ "g": team, "users": [newcomer.id] }))
        .await;
    assert_eq!(data["addGroupMembers"]["memberCount"], 3);

    // Team members hold team_member on the team (task:view), leads team_lead too.
    let team_permissions = "query($id: ID!) { myPermissions(scope: { type: TEAM, id: $id }) }";
    let data = world
        .ok(&lead, team_permissions, json!({ "id": team }))
        .await;
    let names = data["myPermissions"].as_array().unwrap();
    assert!(names.contains(&json!("group:manage_members")));
    let data = world
        .ok(&newcomer, team_permissions, json!({ "id": team }))
        .await;
    assert!(
        !data["myPermissions"]
            .as_array()
            .unwrap()
            .contains(&json!("group:manage_members"))
    );

    // Anyone may leave.
    let remove = "mutation($g: ID!, $users: [ID!]!) { removeGroupMembers(groupId: $g, userIds: $users) { memberCount } }";
    let data = world
        .ok(
            &newcomer,
            remove,
            json!({ "g": team, "users": [newcomer.id] }),
        )
        .await;
    assert_eq!(data["removeGroupMembers"]["memberCount"], 2);

    let audited: Vec<String> = sqlx::query_scalar(
        "SELECT action FROM authz_audit_log WHERE workspace_id = $1::uuid ORDER BY occurred_at, id",
    )
    .bind(&ws)
    .fetch_all(&pool)
    .await
    .unwrap();
    for action in [
        "group.created",
        "group.member_added",
        "membership.granted",
        "group.lead_changed",
        "group.member_removed",
        "membership.revoked",
    ] {
        assert!(
            audited.iter().any(|a| a == action),
            "{action} not audited: {audited:?}"
        );
    }
    world.cleanup().await;
}

const CREATE_DEPARTMENT: &str =
    "mutation($input: CreateDepartmentInput!) { createDepartment(input: $input) { id } }";
const CREATE_POSITION: &str =
    "mutation($input: CreatePositionInput!) { createPosition(input: $input) { id } }";
const ASSIGN: &str = "mutation($input: AssignPositionInput!) { assignPosition(input: $input) { id startsAt endsAt endReason } }";

async fn department(
    world: &World,
    owner: &Person,
    ws: &str,
    name: &str,
    parent: Option<&str>,
) -> String {
    let data = world
        .ok(
            owner,
            CREATE_DEPARTMENT,
            json!({ "input": { "workspaceId": ws, "name": name, "parentId": parent } }),
        )
        .await;
    data["createDepartment"]["id"].as_str().unwrap().to_string()
}

async fn position(
    world: &World,
    owner: &Person,
    ws: &str,
    department: &str,
    title: &str,
    max: Option<i32>,
) -> String {
    let data = world
        .ok(
            owner,
            CREATE_POSITION,
            json!({ "input": { "workspaceId": ws, "departmentId": department, "title": title, "maxHolders": max } }),
        )
        .await;
    data["createPosition"]["id"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn holding_a_position_grants_department_roles_until_it_ends() {
    let Some(pool) = test_pool().await else {
        return;
    };
    let mut world = World::new(&pool).await;
    let owner = world.person("owner").await;
    let dana = world.person("dana").await;
    let ws = world.workspace(&owner, &[(&dana, "member")]).await;

    // Finance / Payables, a Clerk position in Payables, "auditor" granted
    // to the whole Finance department.
    let finance = department(&world, &owner, &ws, "Finance", None).await;
    let payables = department(&world, &owner, &ws, "Payables", Some(&finance)).await;
    let clerk = position(&world, &owner, &ws, &payables, "Clerk", None).await;
    let role_id = auditor_role(&world, &owner, &ws).await;
    world
        .ok(
            &owner,
            GRANT,
            grant_input(&ws, &role_id, "DEPARTMENT", &finance),
        )
        .await;
    assert_eq!(
        world.code(&dana, AUDIT, json!({ "ws": ws })).await,
        "FORBIDDEN"
    );

    // A future-dated holding grants nothing yet.
    let tomorrow = (chrono::Utc::now() + chrono::Duration::days(1)).to_rfc3339();
    let data = world
        .ok(
            &owner,
            ASSIGN,
            json!({ "input": { "positionId": clerk, "userId": dana.id, "startsAt": tomorrow } }),
        )
        .await;
    let future_holding = data["assignPosition"]["id"].as_str().unwrap().to_string();
    assert_eq!(
        world.code(&dana, AUDIT, json!({ "ws": ws })).await,
        "FORBIDDEN"
    );
    let end = "mutation($id: ID!) { endPositionHolding(holderId: $id) { endsAt } }";
    assert_eq!(
        world
            .code(&owner, end, json!({ "id": future_holding }))
            .await,
        "INVALID_DATES"
    );

    // Holding it now grants the department's role through the position.
    let data = world
        .ok(
            &owner,
            ASSIGN,
            json!({ "input": { "positionId": clerk, "userId": dana.id, "endsAt": tomorrow } }),
        )
        .await;
    let holding = data["assignPosition"]["id"].as_str().unwrap().to_string();
    world.ok(&dana, AUDIT, json!({ "ws": ws })).await;

    // The explanation shows the path: department Finance via the Clerk
    // position and the Payables department.
    let explain = "query($ws: ID!, $u: ID) { explainAccess(workspaceId: $ws, userId: $u, permission: \"audit:view\",
        scope: { type: WORKSPACE, id: $ws }) { allowed decision paths { source role { key } principal { __typename ... on Department { name } }
        via { principal { __typename ... on Position { title } ... on Department { name } } } blockedByPrivacy } canGrant { id } } }";
    let data = world
        .ok(&dana, explain, json!({ "ws": ws, "u": null }))
        .await;
    let explanation = &data["explainAccess"];
    assert_eq!(explanation["allowed"], true);
    assert_eq!(explanation["decision"], "ALLOWED");
    let path = explanation["paths"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["source"] == "ROLE_ASSIGNMENT")
        .expect("assignment path");
    assert_eq!(path["principal"]["name"], "Finance");
    assert_eq!(
        path["via"],
        json!([{ "principal": { "__typename": "Position", "title": "Clerk" } }, { "principal": { "__typename": "Department", "name": "Payables" } }])
    );
    assert!(
        explanation["canGrant"]
            .as_array()
            .unwrap()
            .contains(&json!({ "id": owner.id }))
    );
    // Others need access:explain to ask about Dana.
    let member_explain = world
        .code(&dana, explain, json!({ "ws": ws, "u": owner.id }))
        .await;
    assert_eq!(member_explain, "FORBIDDEN");

    // Ending the holding revokes at once.
    world.ok(&owner, end, json!({ "id": holding })).await;
    assert_eq!(
        world.code(&dana, AUDIT, json!({ "ws": ws })).await,
        "FORBIDDEN"
    );

    let audited: Vec<String> = sqlx::query_scalar(
        "SELECT action FROM authz_audit_log WHERE workspace_id = $1::uuid AND target_user_id = $2 ORDER BY occurred_at, id",
    )
    .bind(&ws)
    .bind(&dana.id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        audited,
        vec![
            "position.holder_started",
            "derived.granted",
            "position.holder_ended",
            "derived.revoked"
        ]
    );
    world.cleanup().await;
}

#[tokio::test]
async fn positions_enforce_max_holders_overlaps_and_cycles() {
    let Some(pool) = test_pool().await else {
        return;
    };
    let mut world = World::new(&pool).await;
    let owner = world.person("owner").await;
    let ana = world.person("ana").await;
    let ben = world.person("ben").await;
    let ws = world
        .workspace(&owner, &[(&ana, "member"), (&ben, "member")])
        .await;
    let sales = department(&world, &owner, &ws, "Sales", None).await;
    let emea = department(&world, &owner, &ws, "EMEA", Some(&sales)).await;
    let head = position(&world, &owner, &ws, &sales, "Head of Sales", Some(1)).await;
    let rep = position(&world, &owner, &ws, &emea, "Sales rep", None).await;

    world
        .ok(
            &owner,
            ASSIGN,
            json!({ "input": { "positionId": head, "userId": ana.id } }),
        )
        .await;
    assert_eq!(
        world
            .code(
                &owner,
                ASSIGN,
                json!({ "input": { "positionId": head, "userId": ben.id } })
            )
            .await,
        "POSITION_FULL"
    );
    // Hand-over: Ben replaces Ana from now on.
    let soon = (chrono::Utc::now() + chrono::Duration::seconds(1)).to_rfc3339();
    world
        .ok(&owner, ASSIGN, json!({ "input": { "positionId": head, "userId": ben.id, "startsAt": soon, "replaceCurrentHolder": true } }))
        .await;
    let ended: Option<String> = sqlx::query_scalar(
        "SELECT end_reason FROM position_holders WHERE position_id = $1::uuid AND user_id = $2",
    )
    .bind(&head)
    .bind(&ana.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(ended.as_deref(), Some("replaced"));
    // The same person cannot hold the same position twice at once.
    world
        .ok(
            &owner,
            ASSIGN,
            json!({ "input": { "positionId": rep, "userId": ana.id } }),
        )
        .await;
    assert_eq!(
        world
            .code(
                &owner,
                ASSIGN,
                json!({ "input": { "positionId": rep, "userId": ana.id } })
            )
            .await,
        "HOLDING_OVERLAP"
    );

    // Cycles are refused.
    let update_department =
        "mutation($input: UpdateDepartmentInput!) { updateDepartment(input: $input) { id } }";
    assert_eq!(
        world
            .code(
                &owner,
                update_department,
                json!({ "input": { "departmentId": sales, "parentId": emea } })
            )
            .await,
        "DEPARTMENT_CYCLE"
    );
    let update_position =
        "mutation($input: UpdatePositionInput!) { updatePosition(input: $input) { id } }";
    world
        .ok(
            &owner,
            update_position,
            json!({ "input": { "positionId": rep, "reportsToPositionId": head } }),
        )
        .await;
    assert_eq!(
        world
            .code(
                &owner,
                update_position,
                json!({ "input": { "positionId": head, "reportsToPositionId": rep } })
            )
            .await,
        "REPORTING_CYCLE"
    );
    // Non-empty departments and held positions are protected.
    let delete_department = "mutation($id: ID!) { deleteDepartment(departmentId: $id) }";
    assert_eq!(
        world
            .code(&owner, delete_department, json!({ "id": sales }))
            .await,
        "DEPARTMENT_NOT_EMPTY"
    );
    let delete_position =
        "mutation($id: ID!, $end: Boolean) { deletePosition(positionId: $id, endHoldings: $end) }";
    assert_eq!(
        world
            .code(&owner, delete_position, json!({ "id": rep, "end": false }))
            .await,
        "POSITION_HAS_HOLDERS"
    );
    world
        .ok(&owner, delete_position, json!({ "id": rep, "end": true }))
        .await;
    // Members cannot touch the organisation, but can read it.
    assert_eq!(
        world
            .code(
                &ana,
                CREATE_DEPARTMENT,
                json!({ "input": { "workspaceId": ws, "name": "Mine" } })
            )
            .await,
        "FORBIDDEN"
    );
    let data = world
        .ok(&ana, "query($ws: ID!) { departments(workspaceId: $ws) { name headcount children { name } positions { title isVacant holders { user { id } } } } }", json!({ "ws": ws }))
        .await;
    let sales_node = data["departments"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["name"] == "Sales")
        .unwrap();
    assert_eq!(sales_node["children"], json!([{ "name": "EMEA" }]));
    world.cleanup().await;
}

#[tokio::test]
async fn expiry_applies_on_time_and_the_sweeper_audits_it_once() {
    let Some(pool) = test_pool().await else {
        return;
    };
    let mut world = World::new(&pool).await;
    let owner = world.person("owner").await;
    let contractor = world.person("contractor").await;
    let ws = world.workspace(&owner, &[(&contractor, "member")]).await;
    let role_id = auditor_role(&world, &owner, &ws).await;
    let mut input = grant_input(&ws, &role_id, "USER", &contractor.id);
    input["input"]["expiresAt"] =
        json!((chrono::Utc::now() + chrono::Duration::seconds(2)).to_rfc3339());
    world.ok(&owner, GRANT, input).await;
    world.ok(&contractor, AUDIT, json!({ "ws": ws })).await;

    tokio::time::sleep(Duration::from_millis(2_500)).await;
    // Denied without any sweep: resolution filters by time.
    assert_eq!(
        world.code(&contractor, AUDIT, json!({ "ws": ws })).await,
        "FORBIDDEN"
    );

    // Two sweepers at once still write the expiry exactly once.
    let engine = RbacAuthorizer::new(Some(pool.clone()));
    let broker = EventBroker::default();
    let (first, second) = tokio::join!(
        sweeper::sweep_once(&pool, &engine, &broker),
        sweeper::sweep_once(&pool, &engine, &broker)
    );
    first.unwrap();
    second.unwrap();
    let expired: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM authz_audit_log WHERE workspace_id = $1::uuid AND action = 'assignment.expired'",
    )
    .bind(&ws)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(expired, 1);
    let reason: String = sqlx::query_scalar(
        "SELECT revoke_reason FROM role_assignments WHERE workspace_id = $1::uuid",
    )
    .bind(&ws)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(reason, "expired");
    world.cleanup().await;
}

#[tokio::test]
async fn audit_log_is_append_only_and_goes_with_its_workspace() {
    let Some(pool) = test_pool().await else {
        return;
    };
    let mut world = World::new(&pool).await;
    let owner = world.person("owner").await;
    let ws = world.workspace(&owner, &[]).await;
    auditor_role(&world, &owner, &ws).await;

    let update = sqlx::query(
        "UPDATE authz_audit_log SET action = 'role.deleted' WHERE workspace_id = $1::uuid",
    )
    .bind(&ws)
    .execute(&pool)
    .await;
    assert!(update.unwrap_err().to_string().contains("append-only"));
    let delete = sqlx::query("DELETE FROM authz_audit_log WHERE workspace_id = $1::uuid")
        .bind(&ws)
        .execute(&pool)
        .await;
    assert!(
        delete
            .unwrap_err()
            .to_string()
            .contains("cannot be deleted")
    );

    // Deleting the workspace takes its log along.
    sqlx::query("DELETE FROM workspaces WHERE id = $1::uuid")
        .bind(&ws)
        .execute(&pool)
        .await
        .unwrap();
    let left: i64 =
        sqlx::query_scalar("SELECT count(*) FROM authz_audit_log WHERE workspace_id = $1::uuid")
            .bind(&ws)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(left, 0);
    world.cleanup().await;
}

#[tokio::test]
async fn explanation_lists_every_overlapping_path() {
    let Some(pool) = test_pool().await else {
        return;
    };
    let mut world = World::new(&pool).await;
    let owner = world.person("owner").await;
    let sam = world.person("sam").await;
    let ws = world.workspace(&owner, &[(&sam, "member")]).await;
    let role_id = auditor_role(&world, &owner, &ws).await;
    // Directly, through a group, and through a position: three paths.
    let data = world
        .ok(&owner, CREATE_GROUP, json!({ "input": { "workspaceId": ws, "kind": "GROUP", "name": "Auditors", "handle": "auditors", "memberIds": [sam.id] } }))
        .await;
    let group = data["createGroup"]["id"].as_str().unwrap().to_string();
    let ops = department(&world, &owner, &ws, "Operations", None).await;
    let lead = position(&world, &owner, &ws, &ops, "Ops lead", None).await;
    world
        .ok(
            &owner,
            ASSIGN,
            json!({ "input": { "positionId": lead, "userId": sam.id } }),
        )
        .await;
    world
        .ok(&owner, GRANT, grant_input(&ws, &role_id, "USER", &sam.id))
        .await;
    world
        .ok(&owner, GRANT, grant_input(&ws, &role_id, "GROUP", &group))
        .await;
    world
        .ok(&owner, GRANT, grant_input(&ws, &role_id, "POSITION", &lead))
        .await;

    let query = "query($ws: ID!, $u: ID) { explainAccess(workspaceId: $ws, userId: $u, permission: \"audit:view\",
        scope: { type: WORKSPACE, id: $ws }) { allowed paths { source principal { __typename } } candidateRoles { key } } }";
    // The owner holds access:explain, so may ask about Sam.
    let data = world
        .ok(&owner, query, json!({ "ws": ws, "u": sam.id }))
        .await;
    let mut principals: Vec<&str> = data["explainAccess"]["paths"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["principal"]["__typename"].as_str())
        .collect();
    principals.sort();
    assert_eq!(principals, vec!["Group", "Position", "User"]);
    let candidates: Vec<&str> = data["explainAccess"]["candidateRoles"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["key"].as_str())
        .collect();
    assert_eq!(candidates, vec!["auditor"]);

    // Effective permissions with sources.
    let data = world
        .ok(&sam, "query($ws: ID!) { effectivePermissions(workspaceId: $ws, scope: { type: WORKSPACE, id: $ws }) { name paths { source } } }", json!({ "ws": ws }))
        .await;
    let audit = data["effectivePermissions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "audit:view")
        .unwrap();
    assert_eq!(audit["paths"].as_array().unwrap().len(), 3);
    let view = data["effectivePermissions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "workspace:view")
        .unwrap();
    assert_eq!(view["paths"][0]["source"], "WORKSPACE_ROLE");
    world.cleanup().await;
}

#[tokio::test]
async fn removing_a_member_revokes_and_audits_their_access() {
    let Some(pool) = test_pool().await else {
        return;
    };
    let mut world = World::new(&pool).await;
    let owner = world.person("owner").await;
    let leaver = world.person("leaver").await;
    let ws = world.workspace(&owner, &[(&leaver, "member")]).await;
    let role_id = auditor_role(&world, &owner, &ws).await;
    world
        .ok(
            &owner,
            GRANT,
            grant_input(&ws, &role_id, "USER", &leaver.id),
        )
        .await;
    world
        .ok(&owner, CREATE_GROUP, json!({ "input": { "workspaceId": ws, "kind": "TEAM", "name": "Core", "handle": "core", "memberIds": [leaver.id] } }))
        .await;
    world
        .ok(
            &owner,
            "mutation($ws: ID!, $u: ID!) { removeMember(workspaceId: $ws, userId: $u) }",
            json!({ "ws": ws, "u": leaver.id }),
        )
        .await;
    let audited: Vec<String> = sqlx::query_scalar(
        "SELECT action FROM authz_audit_log WHERE workspace_id = $1::uuid AND target_user_id = $2 ORDER BY occurred_at, id",
    )
    .bind(&ws)
    .bind(&leaver.id)
    .fetch_all(&pool)
    .await
    .unwrap();
    for action in [
        "assignment.revoked",
        "group.member_removed",
        "membership.revoked",
        "member.removed",
    ] {
        assert!(
            audited.iter().any(|a| a == action),
            "{action} missing from {audited:?}"
        );
    }
    world.cleanup().await;
}

#[tokio::test]
async fn my_access_changed_reaches_only_the_affected_member() {
    let Some(pool) = test_pool().await else {
        return;
    };
    let mut world = World::new(&pool).await;
    let owner = world.person("owner").await;
    let target = world.person("target").await;
    let bystander = world.person("bystander").await;
    let ws = world
        .workspace(&owner, &[(&target, "member"), (&bystander, "member")])
        .await;
    let role_id = auditor_role(&world, &owner, &ws).await;
    let schema = graphql::build_schema(world.state.clone());
    let subscription = format!(
        "subscription {{ myAccessChanged(workspaceId: \"{ws}\") {{ workspaceId scopes {{ type label }} }} }}"
    );

    let mut target_stream = schema.execute_stream(
        GraphQLRequest::new(subscription.clone())
            .data(AuthSession::new(Some(target.token.clone()))),
    );
    let mut bystander_stream = schema.execute_stream(
        GraphQLRequest::new(subscription).data(AuthSession::new(Some(bystander.token.clone()))),
    );
    let target_next = tokio::spawn(async move { target_stream.next().await });
    let bystander_next = tokio::spawn(async move {
        tokio::time::timeout(Duration::from_millis(1_500), bystander_stream.next()).await
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    world
        .ok(
            &owner,
            GRANT,
            grant_input(&ws, &role_id, "USER", &target.id),
        )
        .await;

    let response = tokio::time::timeout(Duration::from_secs(5), target_next)
        .await
        .expect("event within 5 s")
        .unwrap()
        .unwrap();
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    let data = response.data.into_json().unwrap();
    assert_eq!(data["myAccessChanged"]["workspaceId"], ws.as_str());
    assert_eq!(data["myAccessChanged"]["scopes"][0]["type"], "WORKSPACE");
    assert!(
        bystander_next.await.unwrap().is_err(),
        "the bystander got an event"
    );
    world.cleanup().await;
}

/// Ids of the built-in roles by key (`project_viewer`, `channel_reader`...).
async fn system_role_id(world: &World, owner: &Person, ws: &str, key: &str) -> String {
    let data = world
        .ok(
            owner,
            "query($ws: ID!) { roles(workspaceId: $ws) { id key } }",
            json!({ "ws": ws }),
        )
        .await;
    data["roles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|role| role["key"] == key)
        .unwrap_or_else(|| panic!("no system role {key}"))["id"]
        .as_str()
        .unwrap()
        .to_string()
}

/// NOT_FOUND, whether the field answers null or an error.
async fn is_hidden(
    world: &World,
    who: &Person,
    query: &str,
    variables: Value,
    field: &str,
) -> bool {
    let body = world.gql(&who.token, query, variables).await;
    error_code(&body) == Some("NOT_FOUND")
        || (body["errors"].is_null() && body["data"][field].is_null())
}

/// The tasks and chat modules register their scopes with the access engine:
/// a grant on one private project or one private channel opens exactly that
/// container, and projects and channels can belong to a team, which then
/// cannot be deleted while it owns them.
#[tokio::test]
async fn module_scopes_take_grants_on_projects_channels_and_teams() {
    let Some(pool) = test_pool().await else {
        return;
    };
    let mut world = World::new(&pool).await;
    let owner = world.person("owner").await;
    let bob = world.person("bob").await;
    let ws = world.workspace(&owner, &[(&bob, "member")]).await;
    let grant_on = |role: &str, scope: Value| {
        json!({ "input": {
            "workspaceId": ws,
            "roleId": role,
            "principals": [{ "type": "USER", "id": bob.id }],
            "scope": scope,
        }})
    };

    // A private project: invisible to bob until he gets project_viewer on it.
    let data = world
        .ok(
            &owner,
            "mutation($input: CreateProjectInput!) { createProject(input: $input) { id } }",
            json!({ "input": { "workspaceId": ws, "key": "SEC", "name": "Secret", "visibility": "PRIVATE" } }),
        )
        .await;
    let project = data["createProject"]["id"].as_str().unwrap().to_string();
    let read_project = "query($id: ID!) { project(id: $id) { id viewerPermissions } }";
    assert!(
        is_hidden(
            &world,
            &bob,
            read_project,
            json!({ "id": project }),
            "project"
        )
        .await
    );
    let viewer_role = system_role_id(&world, &owner, &ws, "project_viewer").await;
    world
        .ok(
            &owner,
            GRANT,
            grant_on(&viewer_role, json!({ "type": "PROJECT", "id": project })),
        )
        .await;
    let data = world.ok(&bob, read_project, json!({ "id": project })).await;
    let held: Vec<&str> = data["project"]["viewerPermissions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p.as_str().unwrap())
        .collect();
    assert!(
        held.contains(&"task:view") && !held.contains(&"task:create"),
        "{held:?}"
    );
    assert_eq!(
        world
            .code(
                &bob,
                "mutation($input: CreateTaskInput!) { createTask(input: $input) { id } }",
                json!({ "input": { "projectId": project, "title": "Nope" } }),
            )
            .await,
        "FORBIDDEN"
    );

    // A private channel: same story with channel_reader, which reads but
    // does not make bob a member (posting still needs membership).
    let data = world
        .ok(
            &owner,
            "mutation($input: CreateChannelInput!) { createChannel(input: $input) { id } }",
            json!({ "input": { "workspaceId": ws, "kind": "PRIVATE", "name": "board" } }),
        )
        .await;
    let channel = data["createChannel"]["id"].as_str().unwrap().to_string();
    let read_channel = "query($id: ID!) { channel(id: $id) { id viewerPermissions } }";
    assert!(
        is_hidden(
            &world,
            &bob,
            read_channel,
            json!({ "id": channel }),
            "channel"
        )
        .await
    );
    let reader_role = system_role_id(&world, &owner, &ws, "channel_reader").await;
    world
        .ok(
            &owner,
            GRANT,
            grant_on(
                &reader_role,
                json!({ "type": "RESOURCE", "resourceType": "channel", "id": channel }),
            ),
        )
        .await;
    let data = world.ok(&bob, read_channel, json!({ "id": channel })).await;
    assert!(
        data["channel"]["viewerPermissions"]
            .as_array()
            .unwrap()
            .contains(&json!("channel:view"))
    );
    assert_eq!(
        world
            .code(
                &bob,
                "mutation($input: SendMessageInput!) { sendMessage(input: $input) { id } }",
                json!({ "input": { "channelId": channel, "body": "hi", "clientMessageId": Uuid::now_v7() } }),
            )
            .await,
        "NOT_A_MEMBER"
    );

    // Team content: a project and a channel in a team keep it from being
    // deleted; unknown teams are refused.
    let data = world
        .ok(
            &owner,
            CREATE_GROUP,
            json!({ "input": { "workspaceId": ws, "kind": "TEAM", "name": "Ops", "handle": "ops", "memberIds": [bob.id] } }),
        )
        .await;
    let team = data["createGroup"]["id"].as_str().unwrap().to_string();
    world
        .ok(
            &bob,
            "mutation($input: CreateProjectInput!) { createProject(input: $input) { id } }",
            json!({ "input": { "workspaceId": ws, "key": "OPS", "name": "Ops", "teamId": team } }),
        )
        .await;
    world
        .ok(
            &owner,
            "mutation($input: CreateChannelInput!) { createChannel(input: $input) { id } }",
            json!({ "input": { "workspaceId": ws, "kind": "PUBLIC", "name": "ops", "teamId": team } }),
        )
        .await;
    assert_eq!(
        world
            .code(
                &owner,
                "mutation($input: CreateProjectInput!) { createProject(input: $input) { id } }",
                json!({ "input": { "workspaceId": ws, "key": "BAD", "name": "Bad", "teamId": Uuid::now_v7() } }),
            )
            .await,
        "TEAM_NOT_FOUND"
    );
    assert_eq!(
        world
            .code(
                &owner,
                "mutation($id: ID!) { deleteGroup(groupId: $id) }",
                json!({ "id": team }),
            )
            .await,
        "TEAM_HAS_CONTENT"
    );
    world.cleanup().await;
}
