//! Chat integration tests: real Postgres, in-memory signing key.
//!
//! They run only when `DATABASE_URL` is set and print a skip notice
//! otherwise. Every test creates its own users (`chat-<uuid>`) and
//! workspaces and deletes them at the end, so tests run in parallel and
//! against a development database. Use a database of your own (for example
//! `postgres://lokkstep:lokkstep@localhost:5432/lokkstep_chat`) when other
//! branches with other migrations share the server.

mod support;

use std::time::Duration;

use async_graphql::Request as GraphQLRequest;
use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use chrono::Utc;
use futures_util::StreamExt;
use lokkstep_api::{
    AppState,
    auth::{AuthSession, Viewer},
    chat::{
        ChatRuntime, ChatService,
        attachments::cleanup_attachments,
        bots::{NewBot, deliver_due},
        channels::NewChannel,
        messages::{HistoryQuery, SendMessage},
        model::{BotKind, BotTrigger, ChannelKind, MessageKind},
        search::{SearchFilters, SearchInput},
    },
    db, graphql, routes,
    storage::local::LocalFsObjectStore,
    workspaces::WorkspaceService,
};
use serde_json::json;
use sqlx::PgPool;
use support::*;
use tower::ServiceExt;
use uuid::Uuid;

/// Connects and migrates, or returns `None` (test skipped) without DATABASE_URL.
async fn test_pool() -> Option<PgPool> {
    let Ok(url) = std::env::var("DATABASE_URL") else {
        eprintln!("DATABASE_URL not set: skipping chat database test");
        return None;
    };
    let pool = db::connect_lazy(&url).expect("valid DATABASE_URL");
    db::run_migrations(&pool).await.expect("migrations");
    Some(pool)
}

/// Users and workspaces of one test, removed with everything they own.
struct Fixture {
    pool: PgPool,
    state: AppState,
    user_ids: Vec<String>,
}

impl Fixture {
    async fn new() -> Option<Self> {
        Some(Self::with_pool(test_pool().await?))
    }

    fn with_pool(pool: PgPool) -> Self {
        let mut state = state_with_auth(Some(pool.clone()));
        state.chat = ChatRuntime {
            bot_secret_key: Some(std::sync::Arc::new([9u8; 32])),
            ..ChatRuntime::default()
        };
        Self {
            pool,
            state,
            user_ids: Vec::new(),
        }
    }

    fn service(&self) -> ChatService<'_> {
        ChatService::from_state(&self.state).unwrap()
    }

    /// A user row and a viewer for it.
    async fn user(&mut self, name: &str) -> Viewer {
        let id = format!("chat-{}", Uuid::new_v4());
        sqlx::query("INSERT INTO users (id, email, display_name) VALUES ($1, $2, $3)")
            .bind(&id)
            .bind(format!("{name}@chat.test"))
            .bind(name)
            .execute(&self.pool)
            .await
            .unwrap();
        self.user_ids.push(id.clone());
        Viewer {
            user_id: id,
            email: Some(format!("{name}@chat.test")),
            display_name: name.to_string(),
            roles: Vec::new(),
            token_expires_at: lokkstep_api::auth::unix_now() + 600,
        }
    }

    /// A workspace owned by `owner`; it gets #general from the trigger.
    async fn workspace(&self, owner: &Viewer) -> Uuid {
        WorkspaceService {
            db: &self.pool,
            events: &self.state.events,
            authorizer: self.state.authorizer.as_ref(),
        }
        .create(owner, "Chat test")
        .await
        .unwrap()
        .id
    }

    async fn add_member(&self, workspace_id: Uuid, user: &Viewer, role: &str) {
        sqlx::query(
            "INSERT INTO workspace_members (workspace_id, user_id, role) VALUES ($1, $2, $3::workspace_role)",
        )
        .bind(workspace_id)
        .bind(&user.user_id)
        .bind(role)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    async fn general(&self, workspace_id: Uuid) -> Uuid {
        sqlx::query_scalar("SELECT id FROM channels WHERE workspace_id = $1 AND name = 'general'")
            .bind(workspace_id)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    async fn cleanup(&self) {
        let workspaces: Vec<Uuid> =
            sqlx::query_scalar("SELECT id FROM workspaces WHERE created_by = ANY($1)")
                .bind(&self.user_ids)
                .fetch_all(&self.pool)
                .await
                .unwrap();
        let bot_users: Vec<String> =
            sqlx::query_scalar("SELECT user_id FROM bots WHERE workspace_id = ANY($1)")
                .bind(&workspaces)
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
        sqlx::query("DELETE FROM users WHERE id = ANY($1) OR id = ANY($2)")
            .bind(&self.user_ids)
            .bind(&bot_users)
            .execute(&self.pool)
            .await
            .unwrap();
    }
}

fn send(channel_id: Uuid, body: &str) -> SendMessage {
    SendMessage {
        channel_id,
        body: body.to_string(),
        thread_root_id: None,
        also_send_to_channel: false,
        attachment_ids: Vec::new(),
        client_message_id: Uuid::new_v4(),
        metadata: None,
    }
}

fn mention(user: &Viewer) -> String {
    format!("<@user:{}>", user.user_id)
}

#[tokio::test]
async fn concurrent_sends_get_unique_gapless_sequence_numbers() {
    let Some(pool) = test_pool().await else {
        return;
    };
    // Enough connections and patience for 100 sends queued on one channel lock.
    let url = std::env::var("DATABASE_URL").unwrap();
    drop(pool);
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(30)
        .acquire_timeout(Duration::from_secs(60))
        .connect_lazy(&url)
        .unwrap();
    let mut fixture = Fixture::with_pool(pool);
    let owner = fixture.user("owner").await;
    let workspace = fixture.workspace(&owner).await;
    let general = fixture.general(workspace).await;
    // 10 people x 10 messages: the send limit is 10 per 10 s per person.
    let mut senders = vec![owner.clone()];
    for index in 0..9 {
        let user = fixture.user(&format!("member{index}")).await;
        fixture.add_member(workspace, &user, "member").await;
        senders.push(user);
    }
    let mut tasks = Vec::new();
    for sender in senders {
        for n in 0..10 {
            let state = fixture.state.clone();
            let sender = sender.clone();
            tasks.push(tokio::spawn(async move {
                ChatService::from_state(&state)
                    .unwrap()
                    .send_message(&sender, send(general, &format!("message {n}")))
                    .await
                    .map(|m| m.seq)
            }));
        }
    }
    let mut seqs = Vec::new();
    for task in tasks {
        seqs.push(task.await.unwrap().expect("send succeeds"));
    }
    seqs.sort();
    assert_eq!(seqs, (1..=100).collect::<Vec<i64>>());
    let last_seq: i64 = sqlx::query_scalar("SELECT last_seq FROM channels WHERE id = $1")
        .bind(general)
        .fetch_one(&fixture.pool)
        .await
        .unwrap();
    assert_eq!(last_seq, 100);
    // One more is over the owner's limit.
    let error = fixture
        .service()
        .send_message(&owner, send(general, "too fast"))
        .await
        .unwrap_err();
    assert_eq!(error.code(), "RATE_LIMITED");
    fixture.cleanup().await;
}

#[tokio::test]
async fn retries_with_the_same_client_id_return_the_first_message() {
    let Some(mut fixture) = Fixture::new().await else {
        return;
    };
    let owner = fixture.user("owner").await;
    let workspace = fixture.workspace(&owner).await;
    let general = fixture.general(workspace).await;
    let service = fixture.service();
    let input = send(general, "hello");
    let first = service.send_message(&owner, input.clone()).await.unwrap();
    let retry = service.send_message(&owner, input).await.unwrap();
    assert_eq!(first.id, retry.id);
    assert_eq!(first.seq, 1);
    let channel = service.find_channel(general).await.unwrap().unwrap();
    assert_eq!(channel.last_seq, 1, "no second seq");
    let events: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM domain_events WHERE workspace_id = $1 AND kind = 'chat.message.created'",
    )
    .bind(workspace)
    .fetch_one(&fixture.pool)
    .await
    .unwrap();
    assert_eq!(events, 1);
    fixture.cleanup().await;
}

#[tokio::test]
async fn read_state_counts_unread_messages_and_mentions() {
    let Some(mut fixture) = Fixture::new().await else {
        return;
    };
    let ana = fixture.user("ana").await;
    let ben = fixture.user("ben").await;
    let workspace = fixture.workspace(&ana).await;
    fixture.add_member(workspace, &ben, "member").await;
    let general = fixture.general(workspace).await;
    let service = fixture.service();

    service
        .send_message(&ana, send(general, &format!("hi {}", mention(&ben))))
        .await
        .unwrap();
    service
        .send_message(&ana, send(general, "plain"))
        .await
        .unwrap();
    let third = service
        .send_message(&ana, send(general, &format!("again {}", mention(&ben))))
        .await
        .unwrap();
    let membership = || {
        let service = fixture.service();
        let ben = ben.user_id.clone();
        async move { service.membership(general, &ben).await.unwrap().unwrap() }
    };
    let state = membership().await;
    assert_eq!(state.mention_count, 2);
    assert_eq!(
        service
            .unread_count(&ben, general, state.last_read_seq)
            .await
            .unwrap(),
        3
    );
    // Ana's own messages are not unread for her.
    let ana_state = service
        .membership(general, &ana.user_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ana_state.last_read_seq, 3);
    assert_eq!(
        service
            .unread_count(&ana, general, ana_state.last_read_seq)
            .await
            .unwrap(),
        0
    );

    // Partial read: one mention left.
    let read = service.mark_channel_read(&ben, general, 2).await.unwrap();
    assert_eq!((read.last_read_seq, read.mention_count), (2, 1));
    // Monotonic: reading "up to 1" changes nothing.
    let read = service.mark_channel_read(&ben, general, 1).await.unwrap();
    assert_eq!((read.last_read_seq, read.mention_count), (2, 1));
    // Mark unread from the first message: both mentions are back.
    let unread = service.mark_channel_unread(&ben, general, 1).await.unwrap();
    assert_eq!((unread.last_read_seq, unread.mention_count), (0, 2));
    // Deleting a mentioning message takes its mention away.
    service.delete_message(&ana, third.id).await.unwrap();
    assert_eq!(membership().await.mention_count, 1);
    // Thread replies do not count in the channel, but make Ben a follower.
    let root = service
        .send_message(&ben, send(general, "question"))
        .await
        .unwrap();
    assert_eq!(
        membership().await.mention_count,
        0,
        "own message reads everything"
    );
    let mut reply = send(general, "answer");
    reply.thread_root_id = Some(root.id);
    service.send_message(&ana, reply).await.unwrap();
    let ben_state = membership().await;
    assert_eq!(
        service
            .unread_count(&ben, general, ben_state.last_read_seq)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        service.unread_thread_count(&ben, workspace).await.unwrap(),
        1
    );
    let (threads, _) = service
        .threads(&ben, workspace, true, None, 10)
        .await
        .unwrap();
    assert_eq!(threads.len(), 1);
    assert_eq!(
        service
            .unread_replies(&ben, root.id, threads[0].follow.last_read_seq)
            .await
            .unwrap(),
        1
    );
    service
        .mark_thread_read(&ben, root.id, i64::MAX)
        .await
        .unwrap();
    assert_eq!(
        service.unread_thread_count(&ben, workspace).await.unwrap(),
        0
    );
    // Mark everything read.
    service.mark_channel_unread(&ben, general, 1).await.unwrap();
    assert_eq!(
        service
            .mark_all_channels_read(&ben, workspace)
            .await
            .unwrap(),
        1
    );
    assert_eq!(membership().await.mention_count, 0);
    fixture.cleanup().await;
}

#[tokio::test]
async fn private_conversations_stay_private_even_for_workspace_admins() {
    let Some(mut fixture) = Fixture::new().await else {
        return;
    };
    let owner = fixture.user("owner").await;
    let member = fixture.user("member").await;
    let outsider = fixture.user("outsider").await;
    let workspace = fixture.workspace(&owner).await;
    fixture.add_member(workspace, &member, "member").await;
    let service = fixture.service();
    let secret = service
        .create_channel(
            &member,
            NewChannel {
                workspace_id: workspace,
                kind: Some(ChannelKind::Private),
                name: "Secret Plans".into(),
                ..NewChannel::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(secret.name.as_deref(), Some("secret-plans"));
    service
        .send_message(&member, send(secret.id, "the launch date is friday"))
        .await
        .unwrap();

    // The owner cannot read it, find it by search, or post in it...
    assert_eq!(
        service
            .readable_channel(&owner, secret.id)
            .await
            .unwrap_err()
            .code(),
        "NOT_FOUND"
    );
    assert_eq!(
        service
            .timeline(&owner, secret.id, HistoryQuery::default())
            .await
            .unwrap_err()
            .code(),
        "NOT_FOUND"
    );
    let search = |viewer: Viewer| {
        let service = fixture.service();
        async move {
            service
                .search_messages(
                    &viewer,
                    SearchInput {
                        workspace_id: workspace,
                        query: "launch".into(),
                        ..SearchInput::default()
                    },
                    None,
                    10,
                )
                .await
                .unwrap()
                .hits
                .len()
        }
    };
    assert_eq!(search(owner.clone()).await, 0);
    assert_eq!(search(member.clone()).await, 1);
    // ...but can archive it (channels:manage_any), not rename it.
    let renamed = service
        .update_channel(
            &owner,
            secret.id,
            lokkstep_api::chat::channels::ChannelChanges {
                name: Some("mine".into()),
                ..Default::default()
            },
        )
        .await;
    assert_eq!(renamed.unwrap_err().code(), "NOT_FOUND");
    let archived = service.set_archived(&owner, secret.id, true).await.unwrap();
    assert!(archived.is_archived());
    assert_eq!(
        service
            .send_message(&member, send(secret.id, "x"))
            .await
            .unwrap_err()
            .code(),
        "ARCHIVED"
    );
    // Outsiders of the workspace learn nothing.
    assert_eq!(
        service
            .readable_channel(&outsider, secret.id)
            .await
            .unwrap_err()
            .code(),
        "NOT_FOUND"
    );
    let general = fixture.general(workspace).await;
    assert_eq!(
        service
            .readable_channel(&outsider, general)
            .await
            .unwrap_err()
            .code(),
        "NOT_FOUND"
    );
    // The default channel cannot be archived.
    assert_eq!(
        service
            .set_archived(&owner, general, true)
            .await
            .unwrap_err()
            .code(),
        "DEFAULT_CHANNEL"
    );
    fixture.cleanup().await;
}

#[tokio::test]
async fn edits_keep_revisions_and_deletes_hide_content() {
    let Some(mut fixture) = Fixture::new().await else {
        return;
    };
    let owner = fixture.user("owner").await;
    let ana = fixture.user("ana").await;
    let ben = fixture.user("ben").await;
    let workspace = fixture.workspace(&owner).await;
    fixture.add_member(workspace, &ana, "member").await;
    fixture.add_member(workspace, &ben, "member").await;
    let general = fixture.general(workspace).await;
    let service = fixture.service();

    let message = service
        .send_message(&ana, send(general, "teh plan"))
        .await
        .unwrap();
    assert_eq!(
        service
            .edit_message(&ben, message.id, "hijack")
            .await
            .unwrap_err()
            .code(),
        "NOT_AUTHOR"
    );
    let edited = service
        .edit_message(&ana, message.id, &format!("the plan {}", mention(&ben)))
        .await
        .unwrap();
    assert!(edited.edited_at.is_some());
    assert_eq!(
        service
            .membership(general, &ben.user_id)
            .await
            .unwrap()
            .unwrap()
            .mention_count,
        1
    );
    let author_view = service.revisions(&ana, &edited).await.unwrap();
    assert_eq!(author_view.len(), 1);
    assert_eq!(author_view[0].body, "teh plan");
    assert_eq!(
        service.revisions(&owner, &edited).await.unwrap().len(),
        1,
        "moderators see them"
    );
    assert!(service.revisions(&ben, &edited).await.unwrap().is_empty());

    service
        .toggle_reaction(&ben, message.id, "👍")
        .await
        .unwrap();
    service
        .toggle_reaction(&owner, message.id, "👍\u{FE0F}")
        .await
        .unwrap();
    let groups = service.reaction_groups(&ben, message.id).await.unwrap();
    assert_eq!(groups.len(), 1, "variation selectors are one emoji");
    assert_eq!(groups[0].count, 2);
    assert!(groups[0].reacted_by_viewer);
    service
        .toggle_reaction(&ben, message.id, "👍")
        .await
        .unwrap();
    assert_eq!(
        service.reaction_groups(&ben, message.id).await.unwrap()[0].count,
        1
    );
    assert_eq!(
        service
            .toggle_reaction(&ben, message.id, "nope")
            .await
            .unwrap_err()
            .code(),
        "INVALID_EMOJI"
    );

    // A moderator deletes it: tombstone, no mention, no reactions.
    assert_eq!(
        service
            .delete_message(&ben, message.id)
            .await
            .unwrap_err()
            .code(),
        "FORBIDDEN"
    );
    service.delete_message(&owner, message.id).await.unwrap();
    let (deleted, _) = service.readable_message(&ben, message.id).await.unwrap();
    assert!(deleted.is_deleted());
    assert_eq!(
        service
            .membership(general, &ben.user_id)
            .await
            .unwrap()
            .unwrap()
            .mention_count,
        0
    );
    assert_eq!(
        service
            .toggle_reaction(&ben, message.id, "👍")
            .await
            .unwrap_err()
            .code(),
        "MESSAGE_DELETED"
    );
    // A deleted root without replies leaves the timeline.
    let page = service
        .timeline(&ana, general, HistoryQuery::default())
        .await
        .unwrap();
    assert!(page.messages.iter().all(|m| m.id != message.id));
    fixture.cleanup().await;
}

#[tokio::test]
async fn direct_messages_and_membership() {
    let Some(mut fixture) = Fixture::new().await else {
        return;
    };
    let ana = fixture.user("ana").await;
    let ben = fixture.user("ben").await;
    let carol = fixture.user("carol").await;
    let outsider = fixture.user("outsider").await;
    let workspace = fixture.workspace(&ana).await;
    fixture.add_member(workspace, &ben, "member").await;
    fixture.add_member(workspace, &carol, "member").await;
    let service = fixture.service();

    let dm = service
        .open_direct_message(&ana, workspace, std::slice::from_ref(&ben.user_id))
        .await
        .unwrap();
    assert_eq!(dm.kind, ChannelKind::Dm);
    let again = service
        .open_direct_message(&ben, workspace, std::slice::from_ref(&ana.user_id))
        .await
        .unwrap();
    assert_eq!(dm.id, again.id, "same people, same conversation");
    assert_eq!(dm.member_count, 2);
    let group = service
        .open_direct_message(
            &ana,
            workspace,
            &[ben.user_id.clone(), carol.user_id.clone()],
        )
        .await
        .unwrap();
    assert_eq!(group.kind, ChannelKind::GroupDm);
    assert_eq!(
        service
            .open_direct_message(&ana, workspace, std::slice::from_ref(&outsider.user_id))
            .await
            .unwrap_err()
            .code(),
        "INVALID_PARTICIPANT"
    );
    let crowd: Vec<String> = (0..16).map(|n| format!("someone-{n}")).collect();
    assert_eq!(
        service
            .open_direct_message(&ana, workspace, &crowd)
            .await
            .unwrap_err()
            .code(),
        "GROUP_DM_TOO_LARGE"
    );
    // Every DM message counts as a mention for the others.
    service
        .send_message(&ana, send(dm.id, "hey"))
        .await
        .unwrap();
    assert_eq!(
        service
            .membership(dm.id, &ben.user_id)
            .await
            .unwrap()
            .unwrap()
            .mention_count,
        1
    );
    assert_eq!(
        service.leave_channel(&ben, dm.id).await.unwrap_err().code(),
        "DM_IMMUTABLE"
    );
    assert_eq!(
        service
            .add_members(&ana, group.id, std::slice::from_ref(&outsider.user_id))
            .await
            .unwrap_err()
            .code(),
        "DM_IMMUTABLE"
    );
    // Carol cannot read Ana and Ben's DM.
    assert_eq!(
        service
            .readable_channel(&carol, dm.id)
            .await
            .unwrap_err()
            .code(),
        "NOT_FOUND"
    );

    // Channels: join, system message, leave.
    let ops = service
        .create_channel(
            &ana,
            NewChannel {
                workspace_id: workspace,
                kind: Some(ChannelKind::Public),
                name: "ops".into(),
                ..NewChannel::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        service
            .create_channel(
                &ben,
                NewChannel {
                    workspace_id: workspace,
                    name: "OPS".into(),
                    ..NewChannel::default()
                },
            )
            .await
            .unwrap_err()
            .code(),
        "CHANNEL_NAME_TAKEN"
    );
    assert_eq!(
        service
            .send_message(&ben, send(ops.id, "hi"))
            .await
            .unwrap_err()
            .code(),
        "NOT_A_MEMBER"
    );
    service.join_channel(&ben, ops.id).await.unwrap();
    service.join_channel(&carol, ops.id).await.unwrap();
    let page = service
        .timeline(&ben, ops.id, HistoryQuery::default())
        .await
        .unwrap();
    assert_eq!(
        page.messages.len(),
        1,
        "joins within 5 minutes are one system message"
    );
    assert_eq!(page.messages[0].kind, MessageKind::System);
    assert_eq!(
        page.messages[0].metadata["userIds"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let ops_now = service.find_channel(ops.id).await.unwrap().unwrap();
    assert_eq!(ops_now.member_count, 3);
    service.leave_channel(&carol, ops.id).await.unwrap();
    assert_eq!(
        service
            .find_channel(ops.id)
            .await
            .unwrap()
            .unwrap()
            .member_count,
        2
    );
    let sidebar = service.sidebar(&ben, workspace).await.unwrap();
    assert_eq!(sidebar.channels.len(), 2, "general and ops");
    assert_eq!(sidebar.direct_messages.len(), 2);
    fixture.cleanup().await;
}

#[tokio::test]
async fn search_finds_words_phrases_and_filters() {
    let Some(mut fixture) = Fixture::new().await else {
        return;
    };
    let ana = fixture.user("ana").await;
    let ben = fixture.user("ben").await;
    let workspace = fixture.workspace(&ana).await;
    fixture.add_member(workspace, &ben, "member").await;
    let general = fixture.general(workspace).await;
    let service = fixture.service();
    let deploy = service
        .send_message(&ana, send(general, "We deploy tonight & x<y at nine"))
        .await
        .unwrap();
    service
        .send_message(&ben, send(general, "nine people deploy tomorrow"))
        .await
        .unwrap();
    let search = |query: &str, filters: SearchFilters| {
        let service = fixture.service();
        let viewer = ben.clone();
        let query = query.to_string();
        async move {
            service
                .search_messages(
                    &viewer,
                    SearchInput {
                        workspace_id: workspace,
                        query,
                        channel_ids: Vec::new(),
                        filters,
                    },
                    None,
                    10,
                )
                .await
                .unwrap()
                .hits
        }
    };
    assert_eq!(search("deploy", SearchFilters::default()).await.len(), 2);
    let phrase = search("\"deploy tomorrow\"", SearchFilters::default()).await;
    assert_eq!(phrase.len(), 1);
    let hits = search("tonight", SearchFilters::default()).await;
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].message.id, deploy.id);
    let highlight = &hits[0].highlight;
    assert!(highlight.contains("<mark>tonight</mark>"), "{highlight}");
    assert!(
        highlight.contains("&amp;") && !highlight.contains("x<y"),
        "{highlight}"
    );
    let from_ana = search(
        "nine",
        SearchFilters {
            author_ids: vec![ana.user_id.clone()],
            ..SearchFilters::default()
        },
    )
    .await;
    assert_eq!(from_ana.len(), 1);
    let error = service
        .search_messages(
            &ben,
            SearchInput {
                workspace_id: workspace,
                query: "  ".into(),
                ..SearchInput::default()
            },
            None,
            10,
        )
        .await
        .unwrap_err();
    assert_eq!(error.code(), "SEARCH_QUERY_INVALID");
    fixture.cleanup().await;
}

#[tokio::test]
async fn attachments_upload_through_local_storage() {
    let Some(mut fixture) = Fixture::new().await else {
        return;
    };
    let directory = std::env::temp_dir().join(format!("lokkstep-chat-{}", Uuid::new_v4()));
    fixture.state.chat = ChatRuntime::default().with_local_storage(LocalFsObjectStore::new(
        &directory,
        b"test signing key",
        "http://api.test",
    ));
    let ana = fixture.user("ana").await;
    let ben = fixture.user("ben").await;
    let workspace = fixture.workspace(&ana).await;
    fixture.add_member(workspace, &ben, "member").await;
    let general = fixture.general(workspace).await;
    let app = routes::app(fixture.state.clone());
    let service = fixture.service();

    // A 1x1 PNG header is enough for the dimensions.
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    png.extend_from_slice(&3u32.to_be_bytes());
    png.extend_from_slice(&2u32.to_be_bytes());
    png.extend_from_slice(&[0u8; 8]);
    let (attachment, ticket) = service
        .create_upload(&ana, workspace, "pixel.png", "image/png", png.len() as i64)
        .await
        .unwrap();
    assert_eq!(
        service
            .complete_upload(&ana, attachment.id)
            .await
            .unwrap_err()
            .code(),
        "UPLOAD_MISMATCH",
        "nothing uploaded yet"
    );
    let path = ticket
        .url
        .strip_prefix("http://api.test")
        .unwrap()
        .to_string();
    let put = |body: Vec<u8>| {
        Request::put(&path)
            .header(header::CONTENT_TYPE, "image/png")
            .body(Body::from(body))
            .unwrap()
    };
    let too_big = app
        .clone()
        .oneshot(put([png.clone(), vec![0]].concat()))
        .await
        .unwrap();
    assert_eq!(too_big.status(), StatusCode::PAYLOAD_TOO_LARGE);
    let ok = app.clone().oneshot(put(png.clone())).await.unwrap();
    assert_eq!(ok.status(), StatusCode::OK);
    let ready = service.complete_upload(&ana, attachment.id).await.unwrap();
    assert_eq!((ready.width, ready.height), (Some(3), Some(2)));
    assert_eq!(ready.size_bytes, Some(png.len() as i64));

    // Only the uploader can attach it, once.
    let mut with_file = send(general, "");
    with_file.attachment_ids = vec![attachment.id];
    assert_eq!(
        service
            .send_message(&ben, with_file.clone())
            .await
            .unwrap_err()
            .code(),
        "ATTACHMENT_NOT_OWNED"
    );
    let message = service.send_message(&ana, with_file).await.unwrap();
    assert!(message.has_attachments);
    let mut again = send(general, "again");
    again.attachment_ids = vec![attachment.id];
    assert_eq!(
        service.send_message(&ana, again).await.unwrap_err().code(),
        "ATTACHMENT_IN_USE"
    );
    // Readers get a working download URL.
    let attachments = service.message_attachments(message.id).await.unwrap();
    let url = service
        .download_url(&attachments[0], true)
        .await
        .unwrap()
        .unwrap();
    let download = app
        .clone()
        .oneshot(
            Request::get(url.strip_prefix("http://api.test").unwrap())
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(download.status(), StatusCode::OK);
    assert!(
        download.headers()[header::CONTENT_DISPOSITION]
            .to_str()
            .unwrap()
            .starts_with("inline")
    );
    let forged = app
        .clone()
        .oneshot(
            Request::get("/storage/file/abc.def")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(forged.status(), StatusCode::FORBIDDEN);

    // Blocked types, limits, and the cleanup of unused uploads.
    assert_eq!(
        service
            .create_upload(&ana, workspace, "setup.exe", "application/octet-stream", 10)
            .await
            .unwrap_err()
            .code(),
        "CONTENT_TYPE_BLOCKED"
    );
    assert_eq!(
        service
            .create_upload(
                &ana,
                workspace,
                "huge.bin",
                "application/octet-stream",
                1 << 40
            )
            .await
            .unwrap_err()
            .code(),
        "UPLOAD_TOO_LARGE"
    );
    let (unused, _) = service
        .create_upload(&ana, workspace, "old.txt", "text/plain", 3)
        .await
        .unwrap();
    sqlx::query("UPDATE attachments SET created_at = now() - interval '25 hours' WHERE id = $1")
        .bind(unused.id)
        .execute(&fixture.pool)
        .await
        .unwrap();
    let store = fixture.state.chat.storage.clone().unwrap();
    assert!(
        cleanup_attachments(&fixture.pool, Some(store.as_ref()), Utc::now())
            .await
            .unwrap()
            >= 1
    );
    let status: String = sqlx::query_scalar("SELECT status::text FROM attachments WHERE id = $1")
        .bind(unused.id)
        .fetch_one(&fixture.pool)
        .await
        .unwrap();
    assert_eq!(status, "deleted");
    let still_ready: String =
        sqlx::query_scalar("SELECT status::text FROM attachments WHERE id = $1")
            .bind(attachment.id)
            .fetch_one(&fixture.pool)
            .await
            .unwrap();
    assert_eq!(still_ready, "ready", "attached files are kept");

    // Without a backend, uploads are refused clearly.
    fixture.state.chat = ChatRuntime::default();
    assert_eq!(
        fixture
            .service()
            .create_upload(&ana, workspace, "a.txt", "text/plain", 3)
            .await
            .unwrap_err()
            .code(),
        "STORAGE_NOT_CONFIGURED"
    );
    let _ = std::fs::remove_dir_all(&directory);
    fixture.cleanup().await;
}

#[tokio::test]
async fn bots_receive_deliveries_and_post_with_their_token() {
    lokkstep_api::tls::install_crypto_provider();
    let Some(mut fixture) = Fixture::new().await else {
        return;
    };
    let owner = fixture.user("owner").await;
    let member = fixture.user("member").await;
    let workspace = fixture.workspace(&owner).await;
    fixture.add_member(workspace, &member, "member").await;
    let general = fixture.general(workspace).await;
    let service = fixture.service();

    let new_bot = |kind, trigger, endpoint: Option<&str>| NewBot {
        workspace_id: workspace,
        kind,
        name: "Deploy bot".into(),
        description: None,
        endpoint_url: endpoint.map(str::to_string),
        trigger: Some(trigger),
        agent_config: None,
    };
    assert_eq!(
        service
            .create_bot(&member, new_bot(BotKind::Agent, BotTrigger::Mentions, None))
            .await
            .unwrap_err()
            .code(),
        "FORBIDDEN",
        "bots:manage is for admins"
    );
    // Port 9 refuses connections: deliveries fail fast and are retried.
    let (webhook, secret) = service
        .create_bot(
            &owner,
            new_bot(
                BotKind::Webhook,
                BotTrigger::Mentions,
                Some("https://127.0.0.1:9/hook"),
            ),
        )
        .await
        .unwrap();
    assert!(secret.unwrap().starts_with("whsec_"));
    let (listener, _) = service
        .create_bot(
            &owner,
            new_bot(BotKind::Agent, BotTrigger::AllMessages, None),
        )
        .await
        .unwrap();
    let (disabled, _) = service
        .create_bot(
            &owner,
            new_bot(BotKind::Agent, BotTrigger::AllMessages, None),
        )
        .await
        .unwrap();
    let bot_ids = vec![
        webhook.user_id.clone(),
        listener.user_id.clone(),
        disabled.user_id.clone(),
    ];
    // Bots join channels only when invited.
    assert!(
        service
            .membership(general, &webhook.user_id)
            .await
            .unwrap()
            .is_none()
    );
    service
        .add_members(&owner, general, &bot_ids)
        .await
        .unwrap();
    service
        .update_bot(
            &owner,
            disabled.id,
            lokkstep_api::chat::bots::BotChanges {
                disabled: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let deliveries = |bot_id: Uuid| {
        let pool = fixture.pool.clone();
        async move {
            sqlx::query_scalar::<_, String>(
                "SELECT event_kind FROM bot_deliveries WHERE bot_id = $1 ORDER BY created_at",
            )
            .bind(bot_id)
            .fetch_all(&pool)
            .await
            .unwrap()
        }
    };
    service
        .send_message(&member, send(general, "no mention"))
        .await
        .unwrap();
    service
        .send_message(
            &member,
            send(
                general,
                &format!("<@user:{}> deploy please", webhook.user_id),
            ),
        )
        .await
        .unwrap();
    assert_eq!(
        deliveries(webhook.id).await,
        vec!["chat.channel.member_joined", "chat.message.created"],
        "mentions bot: only the mention"
    );
    assert_eq!(
        deliveries(listener.id).await,
        vec![
            "chat.channel.member_joined",
            "chat.message.created",
            "chat.message.created"
        ]
    );
    assert_eq!(
        deliveries(disabled.id).await,
        vec!["chat.channel.member_joined"]
    );

    // The worker: agent deliveries succeed, the webhook fails and backs off.
    let http = reqwest::Client::new();
    let now = Utc::now();
    deliver_due(&fixture.pool, &fixture.state.chat, &http, now)
        .await
        .unwrap();
    let (attempts, retry_in, delivered): (i32, f64, bool) = sqlx::query_as(
        "SELECT attempts, extract(epoch FROM next_attempt_at - $2)::float8, delivered_at IS NOT NULL
           FROM bot_deliveries WHERE bot_id = $1 AND event_kind = 'chat.message.created'",
    )
    .bind(webhook.id)
    .bind(now)
    .fetch_one(&fixture.pool)
    .await
    .unwrap();
    assert_eq!((attempts, delivered), (1, false));
    assert!(
        (59.0..=61.0).contains(&retry_in),
        "first retry after a minute, got {retry_in}"
    );
    let undelivered: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM bot_deliveries WHERE bot_id = $1 AND delivered_at IS NULL",
    )
    .bind(listener.id)
    .fetch_one(&fixture.pool)
    .await
    .unwrap();
    assert_eq!(undelivered, 0);

    // Posting with the bot token through GraphQL.
    let (_, token) = service.create_bot_token(&owner, listener.id).await.unwrap();
    let app = routes::app(fixture.state.clone());
    let body = graphql(
        &app,
        Some(&token),
        "mutation($input: SendMessageInput!) { sendMessage(input: $input) { kind author { id } metadata } }",
        json!({ "input": {
            "channelId": general,
            "body": "Deployed v1.2",
            "clientMessageId": Uuid::new_v4(),
            "metadata": { "blocks": [{ "type": "section", "text": "ok" }] }
        }}),
    )
    .await;
    assert_eq!(body["data"]["sendMessage"]["kind"], "BOT", "{body}");
    assert_eq!(
        body["data"]["sendMessage"]["author"]["id"],
        listener.user_id.as_str()
    );
    assert_eq!(body["data"]["sendMessage"]["metadata"]["botHops"], 1);
    // A bot's own message is not delivered back to it.
    assert_eq!(deliveries(listener.id).await.len(), 3);
    // Revoked tokens stop working.
    let tokens = service.bot_tokens(listener.id).await.unwrap();
    service
        .revoke_bot_token(&owner, tokens[0].id)
        .await
        .unwrap();
    let body = graphql(&app, Some(&token), "{ viewer { id } }", json!({})).await;
    assert_eq!(error_code(&body), Some("UNAUTHENTICATED"));
    fixture.cleanup().await;
}

#[tokio::test]
async fn graphql_flow_and_channel_subscription() {
    let Some(mut fixture) = Fixture::new().await else {
        return;
    };
    let app = routes::app(fixture.state.clone());
    let schema = graphql::build_schema(fixture.state.clone());
    // Users signed in through tokens (their rows are created on first use).
    let ana_id = format!("chat-{}", Uuid::new_v4());
    let ben_id = format!("chat-{}", Uuid::new_v4());
    fixture.user_ids.extend([ana_id.clone(), ben_id.clone()]);
    let ana = token_for(&ana_id, "ana@chat.test");
    let ben = token_for(&ben_id, "ben@chat.test");

    let body = graphql(
        &app,
        Some(&ana),
        "mutation { createWorkspace(name: \"Chat\") { id } }",
        json!({}),
    )
    .await;
    let workspace = body["data"]["createWorkspace"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    graphql(&app, Some(&ben), "{ viewer { id } }", json!({})).await;
    sqlx::query("INSERT INTO workspace_members (workspace_id, user_id) VALUES ($1::uuid, $2)")
        .bind(&workspace)
        .bind(&ben_id)
        .execute(&fixture.pool)
        .await
        .unwrap();

    let body = graphql(
        &app,
        Some(&ana),
        "query($ws: ID!) { chatSidebar(workspaceId: $ws) { channels { id name isDefault membership { role } } unreadThreads } }",
        json!({ "ws": workspace }),
    )
    .await;
    let channels = &body["data"]["chatSidebar"]["channels"];
    assert_eq!(channels[0]["name"], "general", "{body}");
    let general = channels[0]["id"].as_str().unwrap().to_string();

    // Ben subscribes to #general, Ana posts.
    let subscription = format!(
        "subscription {{ channelEvents(channelId: \"{general}\") {{ type seq message {{ body author {{ id }} }} }} }}"
    );
    let mut stream = schema.execute_stream(
        GraphQLRequest::new(subscription).data(AuthSession::new(Some(ben.clone()))),
    );
    let next_event = tokio::spawn(async move { stream.next().await });
    tokio::time::sleep(Duration::from_millis(200)).await;
    let send_query =
        "mutation($input: SendMessageInput!) { sendMessage(input: $input) { id seq body } }";
    let body = graphql(
        &app,
        Some(&ana),
        send_query,
        json!({ "input": { "channelId": general, "body": format!("hi <@user:{ben_id}>"), "clientMessageId": Uuid::new_v4() } }),
    )
    .await;
    assert_eq!(body["data"]["sendMessage"]["seq"], 1, "{body}");
    let response = tokio::time::timeout(Duration::from_secs(5), next_event)
        .await
        .expect("event within 5 s")
        .unwrap()
        .expect("stream item");
    let event = response.data.into_json().unwrap();
    assert_eq!(event["channelEvents"]["type"], "MESSAGE_CREATED");
    assert_eq!(event["channelEvents"]["seq"], 1);
    assert_eq!(
        event["channelEvents"]["message"]["author"]["id"],
        ana_id.as_str()
    );

    // Ben's counters, history and a typed error.
    let body = graphql(
        &app,
        Some(&ben),
        "query($id: ID!) { channel(id: $id) { membership { unreadCount mentionCount hasUnread } }
                           messages(input: { channelId: $id }) { edges { cursor node { seq body } } pageInfo { hasPreviousPage } } }",
        json!({ "id": general }),
    )
    .await;
    assert_eq!(
        body["data"]["channel"]["membership"],
        json!({ "unreadCount": 1, "mentionCount": 1, "hasUnread": true }),
        "{body}"
    );
    assert_eq!(
        body["data"]["messages"]["edges"].as_array().unwrap().len(),
        1
    );
    let body = graphql(
        &app,
        Some(&ben),
        send_query,
        json!({ "input": { "channelId": general, "body": "  ", "clientMessageId": Uuid::new_v4() } }),
    )
    .await;
    assert_eq!(error_code(&body), Some("EMPTY_MESSAGE"));
    let body = graphql(
        &app,
        Some(&ben),
        "mutation($id: ID!) { markChannelRead(channelId: $id, seq: 1) { unreadCount mentionCount } }",
        json!({ "id": general }),
    )
    .await;
    assert_eq!(
        body["data"]["markChannelRead"],
        json!({ "unreadCount": 0, "mentionCount": 0 })
    );
    fixture.cleanup().await;
}
