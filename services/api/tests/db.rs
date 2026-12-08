//! Database integration tests: real Postgres, in-memory signing key.
//!
//! They run only when `DATABASE_URL` is set (for example
//! `postgres://lokkstep:lokkstep@localhost:5432/lokkstep`) and print a skip
//! notice otherwise. Every test works with its own users (`itest-<uuid>`)
//! and deletes what it created, so they can run against a dev database and
//! in parallel.

mod support;

use std::time::Duration;

use async_graphql::Request as GraphQLRequest;
use futures_util::StreamExt;
use lokkstep_api::{AppState, auth::AuthSession, db, graphql, routes};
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

/// Users created by one test, removed with everything they own on drop.
struct TestUsers {
    pool: PgPool,
    ids: Vec<String>,
}

impl TestUsers {
    fn new(pool: &PgPool) -> Self {
        Self {
            pool: pool.clone(),
            ids: Vec::new(),
        }
    }

    /// A new unique user id and a token for it.
    fn user(&mut self, name: &str) -> (String, String) {
        let id = format!("itest-{}", Uuid::new_v4());
        self.ids.push(id.clone());
        let token = token_for(&id, &format!("{name}@itest.local"));
        (id, token)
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

/// Adds `user_id` to a workspace with `role`, the way a future invitation
/// flow will (there is no invite mutation yet).
async fn add_member(pool: &PgPool, workspace_id: &str, user_id: &str, role: &str) {
    sqlx::query(
        "INSERT INTO workspace_members (workspace_id, user_id, role)
         VALUES ($1::uuid, $2, $3::workspace_role)",
    )
    .bind(workspace_id)
    .bind(user_id)
    .bind(role)
    .execute(pool)
    .await
    .unwrap();
}

const VIEWER_QUERY: &str = "{ viewer { id email displayName workspaces { id name slug role } } }";

#[tokio::test]
async fn first_sign_in_creates_one_personal_workspace() {
    let Some(pool) = test_pool().await else {
        return;
    };
    let mut users = TestUsers::new(&pool);
    let app = routes::app(state_with_auth(Some(pool.clone())));
    let (id, token) = users.user("ada");

    let body = graphql(&app, Some(&token), VIEWER_QUERY, json!({})).await;
    let viewer = &body["data"]["viewer"];
    assert_eq!(viewer["id"], id.as_str(), "{body}");
    let workspaces = viewer["workspaces"].as_array().unwrap();
    assert_eq!(workspaces.len(), 1);
    assert_eq!(workspaces[0]["name"], "ada's workspace");
    assert_eq!(workspaces[0]["role"], "OWNER");
    assert!(
        workspaces[0]["slug"]
            .as_str()
            .unwrap()
            .starts_with("ada-s-workspace-")
    );

    // Signing in again does not create another one.
    let body = graphql(&app, Some(&token), VIEWER_QUERY, json!({})).await;
    assert_eq!(
        body["data"]["viewer"]["workspaces"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // The creation was recorded in the outbox.
    let kinds: Vec<String> =
        sqlx::query_scalar("SELECT kind FROM domain_events WHERE workspace_id = $1::uuid")
            .bind(workspaces[0]["id"].as_str().unwrap())
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(kinds, vec!["workspace.created"]);
    users.cleanup().await;
}

#[tokio::test]
async fn create_rename_and_read_a_workspace() {
    let Some(pool) = test_pool().await else {
        return;
    };
    let mut users = TestUsers::new(&pool);
    let app = routes::app(state_with_auth(Some(pool.clone())));
    let (owner_id, owner) = users.user("owner");

    let body = graphql(
        &app,
        Some(&owner),
        "mutation($name: String!) { createWorkspace(name: $name) { id name slug } }",
        json!({ "name": "  Product Team  " }),
    )
    .await;
    let created = &body["data"]["createWorkspace"];
    assert_eq!(created["name"], "Product Team", "{body}");
    let workspace_id = created["id"].as_str().unwrap().to_string();
    let slug = created["slug"].as_str().unwrap().to_string();

    let body = graphql(
        &app,
        Some(&owner),
        "mutation($id: ID!) { renameWorkspace(id: $id, name: \"Platform\") { name slug } }",
        json!({ "id": workspace_id }),
    )
    .await;
    assert_eq!(
        body["data"]["renameWorkspace"],
        json!({ "name": "Platform", "slug": slug })
    );

    let body = graphql(
        &app,
        Some(&owner),
        "query($id: ID!) { workspace(id: $id) { name members { user { id email displayName } role } } }",
        json!({ "id": workspace_id }),
    )
    .await;
    assert_eq!(
        body["data"]["workspace"],
        json!({
            "name": "Platform",
            "members": [{ "user": { "id": owner_id, "email": "owner@itest.local", "displayName": "owner" }, "role": "OWNER" }]
        })
    );

    // Invalid names are refused with a stable code.
    for bad in ["", "   ", "line\nbreak"] {
        let body = graphql(
            &app,
            Some(&owner),
            "mutation($name: String!) { createWorkspace(name: $name) { id } }",
            json!({ "name": bad }),
        )
        .await;
        assert_eq!(error_code(&body), Some("INVALID_WORKSPACE_NAME"), "{bad:?}");
    }

    // Each mutation left its event, in order, in the same transaction.
    let kinds: Vec<String> = sqlx::query_scalar(
        "SELECT kind FROM domain_events WHERE workspace_id = $1::uuid ORDER BY id",
    )
    .bind(&workspace_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(kinds, vec!["workspace.created", "workspace.renamed"]);
    users.cleanup().await;
}

#[tokio::test]
async fn outsiders_cannot_see_or_touch_a_workspace() {
    let Some(pool) = test_pool().await else {
        return;
    };
    let mut users = TestUsers::new(&pool);
    let app = routes::app(state_with_auth(Some(pool.clone())));
    let (_, owner) = users.user("owner");
    let (_, outsider) = users.user("outsider");

    let body = graphql(
        &app,
        Some(&owner),
        "mutation { createWorkspace(name: \"Secret\") { id } }",
        json!({}),
    )
    .await;
    let id = body["data"]["createWorkspace"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    for query in [
        "query($id: ID!) { workspace(id: $id) { name } }",
        "mutation($id: ID!) { renameWorkspace(id: $id, name: \"Mine\") { name } }",
    ] {
        let body = graphql(&app, Some(&outsider), query, json!({ "id": id })).await;
        // Same answer as for a workspace that does not exist.
        assert_eq!(error_code(&body), Some("NOT_FOUND"), "{query}");
    }
    let body = graphql(
        &app,
        Some(&outsider),
        "{ workspace(id: \"not-a-uuid\") { name } }",
        json!({}),
    )
    .await;
    assert_eq!(error_code(&body), Some("NOT_FOUND"));
    users.cleanup().await;
}

#[tokio::test]
async fn member_management_rules() {
    let Some(pool) = test_pool().await else {
        return;
    };
    let mut users = TestUsers::new(&pool);
    let app = routes::app(state_with_auth(Some(pool.clone())));
    let (owner_id, owner) = users.user("owner");
    let (admin_id, admin) = users.user("admin");
    let (member_id, member) = users.user("member");

    // Everyone signs in once (creates their user rows).
    for token in [&owner, &admin, &member] {
        graphql(&app, Some(token), "{ viewer { id } }", json!({})).await;
    }
    let body = graphql(
        &app,
        Some(&owner),
        "mutation { createWorkspace(name: \"Team\") { id } }",
        json!({}),
    )
    .await;
    let ws = body["data"]["createWorkspace"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    add_member(&pool, &ws, &admin_id, "admin").await;
    add_member(&pool, &ws, &member_id, "member").await;

    let set_role = "mutation($ws: ID!, $user: ID!, $role: WorkspaceRole!) {
        updateMemberRole(workspaceId: $ws, userId: $user, role: $role) { user { id } role } }";
    let remove = "mutation($ws: ID!, $user: ID!) { removeMember(workspaceId: $ws, userId: $user) }";
    let vars = |user: &str, role: &str| json!({ "ws": ws, "user": user, "role": role });
    let code = |body: Value| error_code(&body).map(str::to_string);

    // Members cannot rename or manage.
    let body = graphql(
        &app,
        Some(&member),
        "mutation($id: ID!) { renameWorkspace(id: $id, name: \"X\") { name } }",
        json!({ "id": ws }),
    )
    .await;
    assert_eq!(code(body).as_deref(), Some("FORBIDDEN"));
    let body = graphql(&app, Some(&member), set_role, vars(&admin_id, "MEMBER")).await;
    assert_eq!(code(body).as_deref(), Some("FORBIDDEN"));

    // Admins cannot touch owners, nor make anyone owner.
    let body = graphql(&app, Some(&admin), set_role, vars(&owner_id, "MEMBER")).await;
    assert_eq!(code(body).as_deref(), Some("FORBIDDEN"));
    let body = graphql(&app, Some(&admin), set_role, vars(&member_id, "OWNER")).await;
    assert_eq!(code(body).as_deref(), Some("FORBIDDEN"));
    let body = graphql(
        &app,
        Some(&admin),
        remove,
        json!({ "ws": ws, "user": owner_id }),
    )
    .await;
    assert_eq!(code(body).as_deref(), Some("FORBIDDEN"));

    // The last owner can neither be demoted nor removed, not even by themselves.
    let body = graphql(&app, Some(&owner), set_role, vars(&owner_id, "ADMIN")).await;
    assert_eq!(code(body).as_deref(), Some("LAST_OWNER"));
    let body = graphql(
        &app,
        Some(&owner),
        remove,
        json!({ "ws": ws, "user": owner_id }),
    )
    .await;
    assert_eq!(code(body).as_deref(), Some("LAST_OWNER"));

    // Admins manage members.
    let body = graphql(&app, Some(&admin), set_role, vars(&member_id, "ADMIN")).await;
    assert_eq!(body["data"]["updateMemberRole"]["role"], "ADMIN", "{body}");
    let body = graphql(&app, Some(&admin), set_role, vars(&member_id, "MEMBER")).await;
    assert_eq!(body["data"]["updateMemberRole"]["role"], "MEMBER");

    // Unknown member.
    let body = graphql(&app, Some(&owner), set_role, vars("itest-nobody", "ADMIN")).await;
    assert_eq!(code(body).as_deref(), Some("NOT_FOUND"));

    // Owner hands over ownership, then can step down.
    let body = graphql(&app, Some(&owner), set_role, vars(&admin_id, "OWNER")).await;
    assert_eq!(body["data"]["updateMemberRole"]["role"], "OWNER", "{body}");
    let body = graphql(&app, Some(&owner), set_role, vars(&owner_id, "MEMBER")).await;
    assert_eq!(body["data"]["updateMemberRole"]["role"], "MEMBER", "{body}");

    // A member may leave by themselves.
    let body = graphql(
        &app,
        Some(&member),
        remove,
        json!({ "ws": ws, "user": member_id }),
    )
    .await;
    assert_eq!(body["data"]["removeMember"], true, "{body}");
    let body = graphql(
        &app,
        Some(&member),
        "query($id: ID!) { workspace(id: $id) { name } }",
        json!({ "id": ws }),
    )
    .await;
    assert_eq!(code(body).as_deref(), Some("NOT_FOUND"));

    let kinds: Vec<String> = sqlx::query_scalar(
        "SELECT kind FROM domain_events WHERE workspace_id = $1::uuid ORDER BY id",
    )
    .bind(&ws)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        kinds,
        vec![
            "workspace.created",
            "member.role_updated",
            "member.role_updated",
            "member.role_updated",
            "member.role_updated",
            "member.removed"
        ]
    );
    users.cleanup().await;
}

#[tokio::test]
async fn concurrent_demotions_keep_an_owner() {
    let Some(pool) = test_pool().await else {
        return;
    };
    let mut users = TestUsers::new(&pool);
    let app = routes::app(state_with_auth(Some(pool.clone())));
    let (a_id, a) = users.user("owner-a");
    let (b_id, b) = users.user("owner-b");
    graphql(&app, Some(&b), "{ viewer { id } }", json!({})).await;
    let body = graphql(
        &app,
        Some(&a),
        "mutation { createWorkspace(name: \"Duo\") { id } }",
        json!({}),
    )
    .await;
    let ws = body["data"]["createWorkspace"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    add_member(&pool, &ws, &b_id, "owner").await;

    // Both owners demote themselves at the same time: one must fail.
    let set_role = "mutation($ws: ID!, $user: ID!) { updateMemberRole(workspaceId: $ws, userId: $user, role: MEMBER) { role } }";
    let (first, second) = tokio::join!(
        graphql(&app, Some(&a), set_role, json!({ "ws": ws, "user": a_id })),
        graphql(&app, Some(&b), set_role, json!({ "ws": ws, "user": b_id })),
    );
    let failures = [&first, &second]
        .iter()
        .filter(|b| error_code(b) == Some("LAST_OWNER"))
        .count();
    assert_eq!(failures, 1, "{first} / {second}");
    let owners: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM workspace_members WHERE workspace_id = $1::uuid AND role = 'owner'",
    )
    .bind(&ws)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(owners, 1);
    users.cleanup().await;
}

#[tokio::test]
async fn workspace_events_stream_to_members_only() {
    let Some(pool) = test_pool().await else {
        return;
    };
    let mut users = TestUsers::new(&pool);
    let state: AppState = state_with_auth(Some(pool.clone()));
    let schema = graphql::build_schema(state.clone());
    let app = routes::app(state);
    let (_, owner) = users.user("owner");
    let (_, outsider) = users.user("outsider");

    let body = graphql(
        &app,
        Some(&owner),
        "mutation { createWorkspace(name: \"Live\") { id } }",
        json!({}),
    )
    .await;
    let ws = body["data"]["createWorkspace"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let subscription = format!(
        "subscription {{ workspaceEvents(workspaceId: \"{ws}\") {{ kind workspaceId payload }} }}"
    );

    // Outsiders get NOT_FOUND and nothing else.
    let mut denied = schema.execute_stream(
        GraphQLRequest::new(subscription.clone()).data(AuthSession::new(Some(outsider.clone()))),
    );
    let first = denied.next().await.unwrap();
    assert_eq!(
        first.errors[0].extensions.as_ref().unwrap().get("code"),
        Some(&async_graphql::Value::from("NOT_FOUND"))
    );

    // The owner receives the rename made through another request.
    let mut stream = schema.execute_stream(
        GraphQLRequest::new(subscription).data(AuthSession::new(Some(owner.clone()))),
    );
    let next_event = tokio::spawn(async move { stream.next().await });
    tokio::time::sleep(Duration::from_millis(200)).await; // let the subscription start
    graphql(
        &app,
        Some(&owner),
        "mutation($id: ID!) { renameWorkspace(id: $id, name: \"Live 2\") { name } }",
        json!({ "id": ws }),
    )
    .await;
    let response = tokio::time::timeout(Duration::from_secs(5), next_event)
        .await
        .expect("event within 5 s")
        .unwrap()
        .unwrap();
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    let data = response.data.into_json().unwrap();
    assert_eq!(data["workspaceEvents"]["kind"], "workspace.renamed");
    assert_eq!(data["workspaceEvents"]["workspaceId"], ws.as_str());
    assert_eq!(data["workspaceEvents"]["payload"]["name"], "Live 2");
    users.cleanup().await;
}
