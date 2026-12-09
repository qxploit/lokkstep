//! Database integration tests of the tasks and projects module: real
//! Postgres, requests through the GraphQL router with locally signed tokens.
//!
//! They run only when `DATABASE_URL` is set and print a skip notice
//! otherwise. Every test signs in its own users (`itest-<uuid>`), works in
//! their personal workspaces and deletes everything on cleanup, so the
//! tests run in parallel against a development database.

mod support;

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_graphql::Request as GraphQLRequest;
use futures_util::{StreamExt, future::BoxFuture};
use lokkstep_api::{
    AppError, AppState,
    auth::AuthSession,
    db, graphql, notifications, routes,
    tasks::{
        TasksService,
        model::TaskRow,
        sources::{SourceContext, TaskSourceDraft, TaskSourceProvider, register_provider},
        task_write::NewTask,
        viewer_for_user,
    },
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

/// One test's world: an app, a schema sharing its event broker, and users
/// removed with everything they own on cleanup.
struct World {
    pool: PgPool,
    state: AppState,
    app: axum::Router,
    user_ids: Vec<String>,
}

/// A signed-in test user.
#[derive(Clone)]
struct Person {
    id: String,
    token: String,
}

impl World {
    async fn new() -> Option<Self> {
        let pool = test_pool().await?;
        let state = state_with_auth(Some(pool.clone()));
        let app = routes::app(state.clone());
        Some(Self {
            pool,
            state,
            app,
            user_ids: Vec::new(),
        })
    }

    /// A new user, signed in once so their row and personal workspace exist.
    async fn person(&mut self, name: &str) -> Person {
        let id = format!("itest-{}", Uuid::new_v4());
        self.user_ids.push(id.clone());
        let token = token_for(&id, &format!("{name}@itest.local"));
        let person = Person { id, token };
        self.gql(&person, "{ viewer { id } }", json!({})).await;
        person
    }

    /// The personal workspace of a user.
    async fn workspace_of(&self, person: &Person) -> String {
        let body = self
            .gql(person, "{ viewer { workspaces { id } } }", json!({}))
            .await;
        body["data"]["viewer"]["workspaces"][0]["id"]
            .as_str()
            .unwrap()
            .to_string()
    }

    async fn gql(&self, person: &Person, query: &str, variables: Value) -> Value {
        graphql(&self.app, Some(&person.token), query, variables).await
    }

    /// Runs a query that must succeed and returns `data`.
    async fn ok(&self, person: &Person, query: &str, variables: Value) -> Value {
        let body = self.gql(person, query, variables).await;
        assert!(body["errors"].is_null(), "unexpected errors: {body}");
        body["data"].clone()
    }

    /// Runs a query that must fail and returns its error code.
    async fn error(&self, person: &Person, query: &str, variables: Value) -> String {
        let body = self.gql(person, query, variables).await;
        error_code(&body)
            .unwrap_or_else(|| panic!("expected an error: {body}"))
            .to_string()
    }

    async fn add_member(&self, workspace_id: &str, person: &Person, role: &str) {
        sqlx::query(
            "INSERT INTO workspace_members (workspace_id, user_id, role)
             VALUES ($1::uuid, $2, $3::workspace_role)",
        )
        .bind(workspace_id)
        .bind(&person.id)
        .bind(role)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    fn service(&self) -> TasksService<'_> {
        TasksService {
            db: self.state.db.as_ref().unwrap(),
            events: &self.state.events,
            authorizer: self.state.authorizer.as_ref(),
        }
    }

    async fn create_project(&self, owner: &Person, ws: &str, key: &str, extra: Value) -> String {
        let mut input = json!({ "workspaceId": ws, "key": key, "name": format!("Project {key}") });
        input
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let data = self
            .ok(
                owner,
                "mutation($input: CreateProjectInput!) { createProject(input: $input) { id key } }",
                json!({ "input": input }),
            )
            .await;
        data["createProject"]["id"].as_str().unwrap().to_string()
    }

    async fn create_task(
        &self,
        person: &Person,
        project: &str,
        title: &str,
        extra: Value,
    ) -> Value {
        let mut input = json!({ "projectId": project, "title": title });
        input
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let data = self
            .ok(
                person,
                "mutation($input: CreateTaskInput!) {
                   createTask(input: $input) { id identifier number version status { id name } }
                 }",
                json!({ "input": input }),
            )
            .await;
        data["createTask"].clone()
    }

    async fn cleanup(&self) {
        let workspaces: Vec<Uuid> =
            sqlx::query_scalar("SELECT id FROM workspaces WHERE created_by = ANY($1)")
                .bind(&self.user_ids)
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
            .bind(&self.user_ids)
            .execute(&self.pool)
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn identifiers_survive_moves_and_key_renames() {
    let Some(mut world) = World::new().await else {
        return;
    };
    let owner = world.person("owner").await;
    let ws = world.workspace_of(&owner).await;
    let eng = world.create_project(&owner, &ws, "ENG", json!({})).await;
    let ops = world.create_project(&owner, &ws, "OPS", json!({})).await;

    // The workspace template gives every project the six default statuses.
    let data = world
        .ok(
            &owner,
            "query($id: ID!) { project(id: $id) { statuses { name category isDefault } viewerPermissions } }",
            json!({ "id": eng }),
        )
        .await;
    let statuses = data["project"]["statuses"].as_array().unwrap();
    assert_eq!(statuses.len(), 6);
    assert_eq!(statuses[1]["name"], "Todo");
    assert_eq!(statuses[1]["isDefault"], true);
    assert!(
        data["project"]["viewerPermissions"]
            .as_array()
            .unwrap()
            .contains(&json!("project:manage_workflow"))
    );

    // Same key twice in a workspace is refused.
    let code = world
        .error(
            &owner,
            "mutation($ws: ID!) { createProject(input: { workspaceId: $ws, key: \"eng\", name: \"Dup\" }) { id } }",
            json!({ "ws": ws }),
        )
        .await;
    assert_eq!(code, "PROJECT_KEY_TAKEN");

    let first = world.create_task(&owner, &eng, "First", json!({})).await;
    let second = world.create_task(&owner, &eng, "Second", json!({})).await;
    assert_eq!(first["identifier"], "ENG-1");
    assert_eq!(second["identifier"], "ENG-2");

    // Move ENG-2 to OPS: new number, the old identifier still resolves.
    let data = world
        .ok(
            &owner,
            "mutation($task: ID!, $project: ID!) {
               moveTaskToProject(taskId: $task, projectId: $project) { identifier status { name } }
             }",
            json!({ "task": second["id"], "project": ops }),
        )
        .await;
    assert_eq!(data["moveTaskToProject"]["identifier"], "OPS-1");
    assert_eq!(data["moveTaskToProject"]["status"]["name"], "Todo");
    let lookup = "query($ws: ID!, $identifier: String!) {
                    taskByIdentifier(workspaceId: $ws, identifier: $identifier) { id identifier }
                  }";
    let data = world
        .ok(&owner, lookup, json!({ "ws": ws, "identifier": "eng-2" }))
        .await;
    assert_eq!(data["taskByIdentifier"]["identifier"], "OPS-1");

    // Numbers are never reused: the next ENG task is ENG-3.
    let third = world.create_task(&owner, &eng, "Third", json!({})).await;
    assert_eq!(third["identifier"], "ENG-3");

    // Renaming the key keeps old identifiers working.
    world
        .ok(
            &owner,
            "mutation($id: ID!) { updateProject(input: { projectId: $id, key: \"WEB\" }) { key } }",
            json!({ "id": eng }),
        )
        .await;
    let data = world
        .ok(&owner, lookup, json!({ "ws": ws, "identifier": "ENG-1" }))
        .await;
    assert_eq!(data["taskByIdentifier"]["identifier"], "WEB-1");

    // The move is in the activity history and the outbox.
    let data = world
        .ok(
            &owner,
            "query($id: ID!) { task(id: $id) { activity { edges { node { kind } } } } }",
            json!({ "id": second["id"] }),
        )
        .await;
    let kinds: Vec<&str> = data["task"]["activity"]["edges"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["node"]["kind"].as_str().unwrap())
        .collect();
    assert!(
        kinds.contains(&"created") && kinds.contains(&"moved_project"),
        "{kinds:?}"
    );
    let events: Vec<String> = sqlx::query_scalar(
        "SELECT kind FROM domain_events WHERE workspace_id = $1::uuid ORDER BY id",
    )
    .bind(&ws)
    .fetch_all(&world.pool)
    .await
    .unwrap();
    for expected in [
        "project.created",
        "task.created",
        "task.moved",
        "project.updated",
    ] {
        assert!(
            events.iter().any(|e| e == expected),
            "{expected} in {events:?}"
        );
    }
    world.cleanup().await;
}

#[tokio::test]
async fn parallel_creations_get_consecutive_numbers() {
    let Some(mut world) = World::new().await else {
        return;
    };
    let owner = world.person("owner").await;
    let ws = world.workspace_of(&owner).await;
    let project = world.create_project(&owner, &ws, "PAR", json!({})).await;
    let project_id: Uuid = project.parse().unwrap();
    // Each creation holds a transaction while the Authorizer reads through
    // its own pool connection, so give the parallel burst a pool that fits.
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(70)
        .connect(&std::env::var("DATABASE_URL").unwrap())
        .await
        .unwrap();
    let mut state = state_with_auth(Some(pool.clone()));
    state.events = world.state.events.clone();
    let viewer = viewer_for_user(&owner.id);
    let mut handles = Vec::new();
    for index in 0..50 {
        let state = state.clone();
        let viewer = viewer.clone();
        handles.push(tokio::spawn(async move {
            let service = TasksService {
                db: state.db.as_ref().unwrap(),
                events: &state.events,
                authorizer: state.authorizer.as_ref(),
            };
            service
                .create_task(
                    &viewer,
                    NewTask {
                        project_id,
                        title: format!("Task {index}"),
                        ..NewTask::default()
                    },
                )
                .await
                .map(|task| task.number)
        }));
    }
    let mut numbers = Vec::new();
    for handle in handles {
        numbers.push(handle.await.unwrap().expect("task created"));
    }
    numbers.sort_unstable();
    assert_eq!(numbers, (1..=50).collect::<Vec<i64>>());
    world.cleanup().await;
}

#[tokio::test]
async fn private_projects_stay_private() {
    let Some(mut world) = World::new().await else {
        return;
    };
    let owner = world.person("owner").await;
    let member = world.person("member").await;
    let admin = world.person("admin").await;
    let outsider = world.person("outsider").await;
    let ws = world.workspace_of(&owner).await;
    world.add_member(&ws, &member, "member").await;
    world.add_member(&ws, &admin, "admin").await;
    let secret = world
        .create_project(&owner, &ws, "SEC", json!({ "visibility": "PRIVATE" }))
        .await;
    let open = world.create_project(&owner, &ws, "OPEN", json!({})).await;
    let task = world
        .create_task(&owner, &secret, "Secret plan", json!({}))
        .await;
    world
        .create_task(&owner, &open, "Secret party", json!({}))
        .await;

    let project_query = "query($id: ID!) { project(id: $id) { id } }";
    let task_query = "query($id: ID!) { task(id: $id) { id title } }";
    let list =
        "query($ws: ID!) { tasks(input: { workspaceId: $ws }) { edges { node { title } } } }";
    let search = "query($ws: ID!) { searchTasks(workspaceId: $ws, query: \"Secret\") { title } }";

    // A workspace member sees the open project's tasks only.
    assert!(
        world
            .ok(&member, project_query, json!({ "id": secret }))
            .await["project"]
            .is_null()
    );
    assert!(
        world
            .ok(&member, task_query, json!({ "id": task["id"] }))
            .await["task"]
            .is_null()
    );
    let titles = world.ok(&member, list, json!({ "ws": ws })).await;
    assert_eq!(titles["tasks"]["edges"].as_array().unwrap().len(), 1);
    let found = world.ok(&member, search, json!({ "ws": ws })).await;
    assert_eq!(found["searchTasks"], json!([{ "title": "Secret party" }]));
    let code = world
        .error(
            &member,
            "mutation($p: ID!) { createTask(input: { projectId: $p, title: \"x\" }) { id } }",
            json!({ "p": secret }),
        )
        .await;
    assert_eq!(code, "NOT_FOUND");

    // Admins manage private projects without reading their tasks.
    assert!(
        !world
            .ok(&admin, project_query, json!({ "id": secret }))
            .await["project"]
            .is_null()
    );
    assert!(
        world
            .ok(&admin, task_query, json!({ "id": task["id"] }))
            .await["task"]
            .is_null()
    );

    // Outsiders learn nothing.
    let code = world.error(&outsider, list, json!({ "ws": ws })).await;
    assert_eq!(code, "NOT_FOUND");

    // As a project viewer, the member reads and comments but cannot edit.
    world
        .ok(
            &owner,
            "mutation($p: ID!, $u: ID!) {
               setProjectMembers(projectId: $p, add: [{ userId: $u, role: VIEWER }]) { id }
             }",
            json!({ "p": secret, "u": member.id }),
        )
        .await;
    let seen = world
        .ok(&member, task_query, json!({ "id": task["id"] }))
        .await;
    assert_eq!(seen["task"]["title"], "Secret plan");
    let code = world
        .error(
            &member,
            "mutation($t: ID!) { updateTask(input: { taskId: $t, title: \"Mine\" }) { id } }",
            json!({ "t": task["id"] }),
        )
        .await;
    assert_eq!(code, "FORBIDDEN");
    world
        .ok(
            &member,
            "mutation($t: ID!) { createComment(input: { taskId: $t, body: \"Looks good\" }) { id } }",
            json!({ "t": task["id"] }),
        )
        .await;

    // Assigning someone who cannot see the project is refused.
    let code = world
        .error(
            &owner,
            "mutation($t: ID!, $u: ID!) { setTaskAssignees(taskId: $t, userIds: [$u]) { id } }",
            json!({ "t": task["id"], "u": admin.id }),
        )
        .await;
    assert_eq!(code, "ASSIGNEE_NO_ACCESS");
    world.cleanup().await;
}

#[tokio::test]
async fn workflows_transitions_and_replacements() {
    let Some(mut world) = World::new().await else {
        return;
    };
    let owner = world.person("owner").await;
    let member = world.person("member").await;
    let ws = world.workspace_of(&owner).await;
    world.add_member(&ws, &member, "member").await;
    let project = world.create_project(&owner, &ws, "WF", json!({})).await;
    let statuses = world
        .ok(
            &owner,
            "query($id: ID!) { project(id: $id) { statuses { id name category isDefault } } }",
            json!({ "id": project }),
        )
        .await["project"]["statuses"]
        .clone();
    let id_of = |name: &str| {
        statuses
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["name"] == name)
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let (todo, doing, review, done) = (
        id_of("Todo"),
        id_of("In progress"),
        id_of("In review"),
        id_of("Done"),
    );
    let task = world
        .create_task(&member, &project, "Ship it", json!({ "statusId": review }))
        .await;
    let other = world
        .create_task(&member, &project, "Plan it", json!({}))
        .await;

    // Keep everything but "In review"; its task needs a replacement.
    let kept: Vec<Value> = statuses
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["name"] != "In review")
        .map(|s| json!({ "id": s["id"], "name": s["name"], "category": s["category"], "color": "#aabbcc", "isDefault": s["isDefault"] }))
        .collect();
    let set_workflow =
        "mutation($input: SetWorkflowInput!) { setWorkflow(input: $input) { statuses { name } } }";
    let code = world
        .error(
            &owner,
            set_workflow,
            json!({ "input": { "projectId": project, "statuses": kept } }),
        )
        .await;
    assert_eq!(code, "STATUS_IN_USE");
    let code = world
        .error(
            &member,
            set_workflow,
            json!({ "input": { "projectId": project, "statuses": kept } }),
        )
        .await;
    assert_eq!(code, "FORBIDDEN");
    world
        .ok(
            &owner,
            set_workflow,
            json!({ "input": {
                "projectId": project,
                "statuses": kept,
                "replacements": [{ "deletedStatusId": review, "replacementStatusId": done }],
                "transitions": [{ "fromStatusId": todo, "toStatusId": doing }]
            } }),
        )
        .await;
    let data = world
        .ok(
            &owner,
            "query($id: ID!) { task(id: $id) { status { name } completedAt } }",
            json!({ "id": task["id"] }),
        )
        .await;
    assert_eq!(data["task"]["status"]["name"], "Done");
    assert!(
        !data["task"]["completedAt"].is_null(),
        "category follows the replacement"
    );

    // Only Todo -> In progress is allowed now.
    let update = "mutation($t: ID!, $s: ID!, $force: Boolean) {
                    updateTask(input: { taskId: $t, statusId: $s, force: $force }) { status { name } }
                  }";
    let code = world
        .error(&member, update, json!({ "t": other["id"], "s": done }))
        .await;
    assert_eq!(code, "TRANSITION_NOT_ALLOWED");
    let code = world
        .error(
            &member,
            update,
            json!({ "t": other["id"], "s": done, "force": true }),
        )
        .await;
    assert_eq!(code, "FORBIDDEN", "forcing needs project:manage_workflow");
    world
        .ok(&member, update, json!({ "t": other["id"], "s": doing }))
        .await;
    world
        .ok(
            &owner,
            update,
            json!({ "t": other["id"], "s": done, "force": true }),
        )
        .await;
    let forced: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM task_activity WHERE task_id = $1::uuid AND kind = 'transition_forced'",
    )
    .bind(other["id"].as_str().unwrap())
    .fetch_one(&world.pool)
    .await
    .unwrap();
    assert_eq!(forced, 1);

    // Incomplete workflows are refused.
    let code = world
        .error(
            &owner,
            set_workflow,
            json!({ "input": { "projectId": project, "statuses": [
                { "name": "Only", "category": "UNSTARTED", "color": "#aabbcc", "isDefault": true }
            ] } }),
        )
        .await;
    assert_eq!(code, "WORKFLOW_INCOMPLETE");
    world.cleanup().await;
}

#[tokio::test]
async fn relations_and_subtasks_refuse_cycles() {
    let Some(mut world) = World::new().await else {
        return;
    };
    let owner = world.person("owner").await;
    let ws = world.workspace_of(&owner).await;
    let project = world.create_project(&owner, &ws, "REL", json!({})).await;
    let a = world.create_task(&owner, &project, "A", json!({})).await;
    let b = world.create_task(&owner, &project, "B", json!({})).await;
    let c = world.create_task(&owner, &project, "C", json!({})).await;
    let relate = "mutation($t: ID!, $o: ID!, $k: TaskRelationKind!) {
                    addTaskRelation(taskId: $t, kind: $k, otherTaskId: $o) { id isBlocked }
                  }";
    world
        .ok(
            &owner,
            relate,
            json!({ "t": a["id"], "o": b["id"], "k": "BLOCKS" }),
        )
        .await;
    world
        .ok(
            &owner,
            relate,
            json!({ "t": b["id"], "o": c["id"], "k": "BLOCKS" }),
        )
        .await;
    let code = world
        .error(
            &owner,
            relate,
            json!({ "t": c["id"], "o": a["id"], "k": "BLOCKS" }),
        )
        .await;
    assert_eq!(code, "BLOCKING_CYCLE");
    let code = world
        .error(
            &owner,
            relate,
            json!({ "t": a["id"], "o": b["id"], "k": "BLOCKS" }),
        )
        .await;
    assert_eq!(code, "RELATION_EXISTS");
    // Relates is symmetric: the reverse is the same relation.
    world
        .ok(
            &owner,
            relate,
            json!({ "t": a["id"], "o": c["id"], "k": "RELATES" }),
        )
        .await;
    let code = world
        .error(
            &owner,
            relate,
            json!({ "t": c["id"], "o": a["id"], "k": "RELATES" }),
        )
        .await;
    assert_eq!(code, "RELATION_EXISTS");

    let blocked = "query($id: ID!) { task(id: $id) { isBlocked relations { kind direction task { identifier } } } }";
    let data = world.ok(&owner, blocked, json!({ "id": b["id"] })).await;
    assert_eq!(data["task"]["isBlocked"], true);
    assert_eq!(data["task"]["relations"].as_array().unwrap().len(), 2);

    // Sub-tasks: counters and cycle refusal.
    let parent_update = "mutation($t: ID!, $p: ID!) {
                           updateTask(input: { taskId: $t, parentTaskId: $p }) { id }
                         }";
    world
        .ok(&owner, parent_update, json!({ "t": b["id"], "p": a["id"] }))
        .await;
    let code = world
        .error(&owner, parent_update, json!({ "t": a["id"], "p": b["id"] }))
        .await;
    assert_eq!(code, "PARENT_CYCLE");
    let data = world
        .ok(
            &owner,
            "query($id: ID!) { task(id: $id) { subtaskCount subtasks { edges { node { identifier } } } } }",
            json!({ "id": a["id"] }),
        )
        .await;
    assert_eq!(data["task"]["subtaskCount"], 1);
    assert_eq!(
        data["task"]["subtasks"]["edges"][0]["node"]["identifier"],
        "REL-2"
    );

    // Deleting the parent turns its sub-task into a top-level task.
    world
        .ok(
            &owner,
            "mutation($ids: [ID!]!) { deleteTasks(taskIds: $ids) }",
            json!({ "ids": [a["id"]] }),
        )
        .await;
    let data = world
        .ok(
            &owner,
            "query($id: ID!) { task(id: $id) { parent { id } } }",
            json!({ "id": b["id"] }),
        )
        .await;
    assert!(data["task"]["parent"].is_null());
    let restored = world
        .ok(
            &owner,
            "mutation($ids: [ID!]!) { restoreTasks(taskIds: $ids) { identifier } }",
            json!({ "ids": [a["id"]] }),
        )
        .await;
    assert_eq!(restored["restoreTasks"][0]["identifier"], "REL-1");
    world.cleanup().await;
}

#[tokio::test]
async fn comments_mentions_and_notifications() {
    let Some(mut world) = World::new().await else {
        return;
    };
    let owner = world.person("owner").await;
    let ana = world.person("ana").await;
    let ws = world.workspace_of(&owner).await;
    world.add_member(&ws, &ana, "member").await;
    let project = world.create_project(&owner, &ws, "COM", json!({})).await;
    let task = world
        .create_task(
            &owner,
            &project,
            "Review",
            json!({ "assigneeIds": [ana.id] }),
        )
        .await;

    let inbox = "query($ws: ID!) {
                   unreadNotificationCount(workspaceId: $ws)
                   notifications(workspaceId: $ws) { edges { node { id kind eventCount subject { ... on Task { identifier } } } } }
                 }";
    let data = world.ok(&ana, inbox, json!({ "ws": ws })).await;
    assert_eq!(data["unreadNotificationCount"], 1);
    let first = &data["notifications"]["edges"][0]["node"];
    assert_eq!(first["kind"], "task.assigned");
    assert_eq!(first["subject"]["identifier"], "COM-1");
    // The actor is never notified of their own change.
    let data = world.ok(&owner, inbox, json!({ "ws": ws })).await;
    assert_eq!(data["unreadNotificationCount"], 0);

    // A comment mentioning Ana: she gets "mentioned" (same inbox row, grouped).
    let comment = world
        .ok(
            &owner,
            "mutation($t: ID!, $body: String!) {
               createComment(input: { taskId: $t, body: $body }) { id body version }
             }",
            json!({ "t": task["id"], "body": format!("<@user:{}> can you check COM-1?", ana.id) }),
        )
        .await["createComment"]
        .clone();
    assert!(
        comment["body"]
            .as_str()
            .unwrap()
            .contains(&format!("<task:{}>", task["id"].as_str().unwrap())),
        "plain identifiers become task tokens: {comment}"
    );
    let data = world.ok(&ana, inbox, json!({ "ws": ws })).await;
    let row = &data["notifications"]["edges"][0]["node"];
    assert_eq!(row["kind"], "task.mentioned");
    assert_eq!(row["eventCount"], 2);

    // Ana replies; the owner (creator, subscribed) gets "commented".
    world
        .ok(
            &ana,
            "mutation($t: ID!, $p: ID!) { createComment(input: { taskId: $t, body: \"Done\", parentCommentId: $p }) { id } }",
            json!({ "t": task["id"], "p": comment["id"] }),
        )
        .await;
    let data = world.ok(&owner, inbox, json!({ "ws": ws })).await;
    assert_eq!(
        data["notifications"]["edges"][0]["node"]["kind"],
        "task.commented"
    );

    // Replaying the outbox creates nothing new (idempotent by event id).
    let before: i64 =
        sqlx::query_scalar("SELECT count(*) FROM notification_deliveries WHERE recipient_id = $1")
            .bind(&ana.id)
            .fetch_one(&world.pool)
            .await
            .unwrap();
    let events: Vec<lokkstep_api::events::DomainEvent> = sqlx::query_as(
        "SELECT id, workspace_id, kind, payload, created_at FROM domain_events WHERE workspace_id = $1::uuid",
    )
    .bind(&ws)
    .fetch_all(&world.pool)
    .await
    .unwrap();
    notifications::consume(
        &world.pool,
        world.state.authorizer.as_ref(),
        &world.state.events,
        &events,
    )
    .await;
    let after: i64 =
        sqlx::query_scalar("SELECT count(*) FROM notification_deliveries WHERE recipient_id = $1")
            .bind(&ana.id)
            .fetch_one(&world.pool)
            .await
            .unwrap();
    assert_eq!(before, after);

    // Backlinks: the comment mentions the task.
    let data = world
        .ok(
            &owner,
            "query($id: ID!) { task(id: $id) { mentionedIn { edges { node { sourceKind excerpt } } } } }",
            json!({ "id": task["id"] }),
        )
        .await;
    assert_eq!(
        data["task"]["mentionedIn"]["edges"][0]["node"]["sourceKind"],
        "task_comment"
    );

    // Edits keep revisions, visible to the author.
    let edit = "mutation($c: ID!, $v: Int) { updateComment(commentId: $c, body: \"Edited\", expectedVersion: $v) { body version revisions { body } } }";
    let data = world
        .ok(
            &owner,
            edit,
            json!({ "c": comment["id"], "v": comment["version"] }),
        )
        .await;
    assert_eq!(
        data["updateComment"]["revisions"].as_array().unwrap().len(),
        1
    );
    let code = world
        .error(&owner, edit, json!({ "c": comment["id"], "v": 1 }))
        .await;
    assert_eq!(code, "VERSION_CONFLICT");
    let code = world.error(&ana, edit, json!({ "c": comment["id"] })).await;
    assert_eq!(code, "FORBIDDEN", "only the author edits");

    // Reactions toggle.
    let react = "mutation($c: ID!) { toggleCommentReaction(commentId: $c, emoji: \"👍\") { reactions { emoji count viewerReacted } } }";
    let data = world.ok(&ana, react, json!({ "c": comment["id"] })).await;
    assert_eq!(data["toggleCommentReaction"]["reactions"][0]["count"], 1);
    let data = world.ok(&ana, react, json!({ "c": comment["id"] })).await;
    assert_eq!(data["toggleCommentReaction"]["reactions"], json!([]));

    // Inbox actions.
    let id = world.ok(&ana, inbox, json!({ "ws": ws })).await["notifications"]["edges"][0]["node"]
        ["id"]
        .clone();
    world
        .ok(
            &ana,
            "mutation($ws: ID!) { markNotificationsRead(workspaceId: $ws, all: true) }",
            json!({ "ws": ws }),
        )
        .await;
    assert_eq!(
        world.ok(&ana, inbox, json!({ "ws": ws })).await["unreadNotificationCount"],
        0
    );
    world
        .ok(
            &ana,
            "mutation($id: ID!) { snoozeNotification(id: $id, until: \"2099-01-01T09:00:00Z\") { snoozedUntil } }",
            json!({ "id": id }),
        )
        .await;
    let data = world.ok(&ana, inbox, json!({ "ws": ws })).await;
    assert_eq!(
        data["notifications"]["edges"],
        json!([]),
        "snoozed rows are hidden"
    );
    world.cleanup().await;
}

#[tokio::test]
async fn filters_groups_views_and_pagination() {
    let Some(mut world) = World::new().await else {
        return;
    };
    let owner = world.person("owner").await;
    let ws = world.workspace_of(&owner).await;
    let project = world.create_project(&owner, &ws, "FIL", json!({})).await;
    for (title, priority) in [
        ("Fire", "URGENT"),
        ("Bug", "HIGH"),
        ("Chore", "LOW"),
        ("Idea", "NONE"),
        ("Polish", "MEDIUM"),
    ] {
        world
            .create_task(&owner, &project, title, json!({ "priority": priority }))
            .await;
    }
    let urgent = world
        .ok(
            &owner,
            "query($input: TaskQueryInput!) { tasks(input: $input) { edges { node { title } } } }",
            json!({ "input": { "workspaceId": ws, "filter": {
                "v": 1, "op": "and", "conditions": [{ "field": "priority", "cmp": "lte", "value": 2 }]
            } } }),
        )
        .await;
    let titles: Vec<&str> = urgent["tasks"]["edges"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["node"]["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles, ["Fire", "Bug"]);

    // Pages by priority: urgent first, no priority last, nothing repeated.
    let page = "query($input: TaskQueryInput!, $after: String) {
                  tasks(input: $input, first: 2, after: $after) {
                    edges { node { title } } pageInfo { hasNextPage endCursor }
                  }
                }";
    let input = json!({ "workspaceId": ws, "projectId": project, "orderBy": "PRIORITY" });
    let mut seen = Vec::new();
    let mut after = Value::Null;
    loop {
        let data = world
            .ok(&owner, page, json!({ "input": input, "after": after }))
            .await;
        for edge in data["tasks"]["edges"].as_array().unwrap() {
            seen.push(edge["node"]["title"].as_str().unwrap().to_string());
        }
        if data["tasks"]["pageInfo"]["hasNextPage"] != true {
            break;
        }
        after = data["tasks"]["pageInfo"]["endCursor"].clone();
    }
    assert_eq!(seen, ["Fire", "Bug", "Polish", "Chore", "Idea"]);
    let code = world
        .error(
            &owner,
            page,
            json!({ "input": { "workspaceId": ws, "orderBy": "TITLE" }, "after": after }),
        )
        .await;
    assert_eq!(code, "INVALID_CURSOR");
    let code = world
        .error(
            &owner,
            page,
            json!({ "input": { "workspaceId": ws, "filter": { "v": 1, "op": "and", "conditions": [{ "field": "color", "cmp": "in", "value": ["x"] }] } } }),
        )
        .await;
    assert_eq!(code, "INVALID_FILTER");

    // Groups by priority with counts, each group pages its own tasks.
    let data = world
        .ok(
            &owner,
            "query($input: TaskQueryInput!) {
               taskGroups(input: $input, groupBy: PRIORITY) { key label count tasks { edges { node { title } } } }
             }",
            json!({ "input": { "workspaceId": ws } }),
        )
        .await;
    let groups = data["taskGroups"].as_array().unwrap();
    assert_eq!(groups.len(), 5);
    assert_eq!(groups[0]["label"], "Urgent");
    assert_eq!(groups[4]["label"], "No priority");
    assert_eq!(groups[0]["tasks"]["edges"][0]["node"]["title"], "Fire");

    // A saved view reuses its filter.
    let view = world
        .ok(
            &owner,
            "mutation($input: SavedViewInput!) { createSavedView(input: $input) { id } }",
            json!({ "input": {
                "workspaceId": ws, "name": "Hot", "layout": "LIST",
                "filter": { "v": 1, "op": "and", "conditions": [{ "field": "priority", "cmp": "in", "value": [1] }] },
                "display": { "v": 1, "group_by": "status" }
            } }),
        )
        .await["createSavedView"]["id"]
        .clone();
    let data = world
        .ok(
            &owner,
            "query($input: TaskQueryInput!) { tasks(input: $input) { edges { node { title } } } }",
            json!({ "input": { "workspaceId": ws, "viewId": view } }),
        )
        .await;
    assert_eq!(data["tasks"]["edges"].as_array().unwrap().len(), 1);
    let pinned = world
        .ok(
            &owner,
            "mutation($v: ID!) { pinSavedView(viewId: $v, pinned: true) { isPinned } }",
            json!({ "v": view }),
        )
        .await;
    assert_eq!(pinned["pinSavedView"]["isPinned"], true);
    world.cleanup().await;
}

/// A source provider for tests: "note:<text>" sources, "secret" is hidden.
struct NoteSource {
    after_created_calls: Arc<AtomicUsize>,
}

impl TaskSourceProvider for NoteSource {
    fn kind(&self) -> &'static str {
        "test_note"
    }

    fn load<'a>(
        &'a self,
        _ctx: &'a SourceContext<'a>,
        _workspace_id: Uuid,
        source_id: &'a str,
    ) -> BoxFuture<'a, Result<TaskSourceDraft, AppError>> {
        Box::pin(async move {
            if source_id == "secret" {
                return Err(AppError::NotFound("no".into()));
            }
            Ok(TaskSourceDraft {
                suggested_title: format!("Note {source_id}"),
                description_markdown: format!("> {source_id}"),
                suggested_assignee_ids: vec!["nobody-can-see".into()],
                suggested_due_date: None,
                snapshot: json!({ "excerpt": source_id }),
            })
        })
    }

    fn after_created<'a>(
        &'a self,
        _ctx: &'a SourceContext<'a>,
        _task: &'a TaskRow,
        _draft: &'a TaskSourceDraft,
        _options: &'a Value,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            self.after_created_calls.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
    }
}

#[tokio::test]
async fn tasks_can_be_created_from_a_source() {
    let Some(mut world) = World::new().await else {
        return;
    };
    let calls = Arc::new(AtomicUsize::new(0));
    register_provider(Arc::new(NoteSource {
        after_created_calls: calls.clone(),
    }));
    let owner = world.person("owner").await;
    let ws = world.workspace_of(&owner).await;
    let project = world.create_project(&owner, &ws, "SRC", json!({})).await;
    let create = "mutation($input: CreateTaskFromSourceInput!) {
                    createTaskFromSource(input: $input) {
                      identifier title assignees { id } sources { kind sourceId snapshot }
                    }
                  }";
    let input = |kind: &str, id: &str| {
        json!({ "input": {
            "workspaceId": ws,
            "source": { "kind": kind, "id": id },
            "task": { "projectId": project, "title": "" }
        } })
    };
    let data = world.ok(&owner, create, input("test_note", "hello")).await;
    let task = &data["createTaskFromSource"];
    assert_eq!(task["title"], "Note hello");
    assert_eq!(
        task["assignees"],
        json!([]),
        "unknown suggested assignees are dropped"
    );
    assert_eq!(task["sources"][0]["kind"], "test_note");
    assert_eq!(task["sources"][0]["snapshot"]["excerpt"], "hello");
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "after_created runs after commit"
    );

    assert_eq!(
        world
            .error(&owner, create, input("test_note", "secret"))
            .await,
        "SOURCE_NOT_FOUND"
    );
    assert_eq!(
        world
            .error(&owner, create, input("carrier_pigeon", "x"))
            .await,
        "UNKNOWN_SOURCE_KIND"
    );
    let draft = world
        .ok(
            &owner,
            "query($ws: ID!) { prepareTaskFromSource(workspaceId: $ws, source: { kind: \"test_note\", id: \"draft\" }) { suggestedTitle descriptionMarkdown } }",
            json!({ "ws": ws }),
        )
        .await;
    assert_eq!(
        draft["prepareTaskFromSource"]["suggestedTitle"],
        "Note draft"
    );
    let event: Value = sqlx::query_scalar(
        "SELECT payload FROM domain_events WHERE workspace_id = $1::uuid AND kind = 'task.created' AND payload ? 'source'",
    )
    .bind(&ws)
    .fetch_one(&world.pool)
    .await
    .unwrap();
    assert_eq!(
        event["source"],
        json!({ "kind": "test_note", "id": "hello" })
    );
    world.cleanup().await;
}

#[tokio::test]
async fn project_task_events_stream_live_and_stop_on_access_loss() {
    let Some(mut world) = World::new().await else {
        return;
    };
    let owner = world.person("owner").await;
    let member = world.person("member").await;
    let ws = world.workspace_of(&owner).await;
    world.add_member(&ws, &member, "member").await;
    let project = world
        .create_project(
            &owner,
            &ws,
            "LIVE",
            json!({ "visibility": "PRIVATE", "memberIds": [member.id] }),
        )
        .await;
    let schema = graphql::build_schema(world.state.clone());
    let subscription = format!(
        "subscription {{ projectTaskEvents(projectId: \"{project}\") {{ type fields task {{ identifier }} }} }}"
    );
    let mut stream = schema.execute_stream(
        GraphQLRequest::new(subscription).data(AuthSession::new(Some(member.token.clone()))),
    );
    let next = tokio::spawn(async move {
        let first = stream.next().await;
        let second = stream.next().await;
        let third = stream.next().await;
        (first, second, third)
    });
    tokio::time::sleep(Duration::from_millis(300)).await; // let the subscription start
    world
        .create_task(&owner, &project, "Live one", json!({}))
        .await;
    // Removing the member from the project revokes access.
    world
        .ok(
            &owner,
            "mutation($p: ID!, $u: ID!) { setProjectMembers(projectId: $p, removeUserIds: [$u]) { id } }",
            json!({ "p": project, "u": member.id }),
        )
        .await;
    world
        .create_task(&owner, &project, "Hidden one", json!({}))
        .await;
    let (first, second, third) = tokio::time::timeout(Duration::from_secs(10), next)
        .await
        .expect("events within 10 s")
        .unwrap();
    let first = first.unwrap().data.into_json().unwrap();
    assert_eq!(first["projectTaskEvents"]["type"], "CREATED");
    assert_eq!(first["projectTaskEvents"]["task"]["identifier"], "LIVE-1");
    let second = second.unwrap().data.into_json().unwrap();
    assert_eq!(second["projectTaskEvents"]["type"], "ACCESS_REVOKED");
    assert!(second["projectTaskEvents"]["task"].is_null());
    assert!(third.is_none(), "the stream ends after ACCESS_REVOKED");
    world.cleanup().await;
}

#[tokio::test]
async fn reminders_notify_once_per_due_date() {
    let Some(mut world) = World::new().await else {
        return;
    };
    let owner = world.person("owner").await;
    let ana = world.person("ana").await;
    let ws = world.workspace_of(&owner).await;
    world.add_member(&ws, &ana, "member").await;
    let project = world.create_project(&owner, &ws, "DUE", json!({})).await;
    let today = chrono::Utc::now().date_naive();
    let task = world
        .create_task(
            &owner,
            &project,
            "Pay invoice",
            json!({ "assigneeIds": [ana.id], "dueDate": (today + chrono::Duration::days(1)).to_string() }),
        )
        .await;
    let task_id: Uuid = task["id"].as_str().unwrap().parse().unwrap();
    let service = world.service();
    let first = notifications::run_reminders(service.db, service.authorizer, service.events, today)
        .await
        .unwrap();
    assert!(first >= 1);
    let again = notifications::run_reminders(service.db, service.authorizer, service.events, today)
        .await
        .unwrap();
    let sent: i64 =
        sqlx::query_scalar("SELECT count(*) FROM task_reminders_sent WHERE task_id = $1")
            .bind(task_id)
            .fetch_one(&world.pool)
            .await
            .unwrap();
    assert_eq!(sent, 1, "deduplicated ({again} other reminders ran)");
    let kind: String = sqlx::query_scalar(
        "SELECT kind FROM notifications WHERE recipient_id = $1 AND subject_id = $2",
    )
    .bind(&ana.id)
    .bind(task_id)
    .fetch_one(&world.pool)
    .await
    .unwrap();
    assert_eq!(kind, "task.due_soon");
    world.cleanup().await;
}
