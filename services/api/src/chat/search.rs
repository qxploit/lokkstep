//! Message search: the indexing contract for the future search module, the
//! [`MessageSearch`] trait, and the Postgres full-text implementation used
//! until then ([`PgMessageSearch`]).
//!
//! Permissions are applied at query time: the caller passes the ids of the
//! conversations the viewer can read *now* (public channels plus their
//! memberships), never trusting an ACL stored with the document. A search
//! module (OpenSearch) later implements the same trait and indexes
//! [`SearchDocument`]s from the `chat.message.*` and `chat.channel.*`
//! domain events.

use chrono::{DateTime, Utc};
use futures_util::future::BoxFuture;
use serde::Serialize;
use sqlx::PgPool;
use uuid::Uuid;

use super::{
    ChatService,
    model::{ChannelRow, MESSAGE_COLUMNS, MessageRow},
    permissions::ChatPermission,
};
use crate::{AppError, auth::Viewer};

/// Longest query, in characters.
pub const MAX_QUERY_CHARS: usize = 500;
/// Markers around matches in `ts_headline` output (private-use characters
/// that cannot be confused with HTML); replaced by `<mark>` after escaping.
const MATCH_START: char = '\u{E000}';
const MATCH_END: char = '\u{E001}';

/// One message as the search module indexes it (spec 03 section 10).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SearchDocument {
    pub id: Uuid,
    /// Always `chat_message`.
    pub kind: &'static str,
    pub workspace_id: Uuid,
    pub channel_id: Uuid,
    pub channel_kind: &'static str,
    pub thread_root_id: Option<Uuid>,
    pub author_id: Option<String>,
    /// Plain text: Markdown markers removed, tokens kept as written.
    pub body_text: String,
    pub mentioned_user_ids: Vec<String>,
    pub has_attachments: bool,
    pub attachment_names: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub edited_at: Option<DateTime<Utc>>,
    pub acl: SearchAcl,
}

/// Coarse access facts stored with a document; the query-time filter is
/// what actually protects private conversations.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SearchAcl {
    /// Always `channel`.
    pub scope: &'static str,
    pub channel_id: Uuid,
    pub public: bool,
}

/// Builds the document of a message (pure; the indexer loads the rows).
pub fn search_document(
    message: &MessageRow,
    channel: &ChannelRow,
    mentioned_user_ids: Vec<String>,
    attachment_names: Vec<String>,
) -> SearchDocument {
    SearchDocument {
        id: message.id,
        kind: "chat_message",
        workspace_id: message.workspace_id,
        channel_id: channel.id,
        channel_kind: channel.kind.as_str(),
        thread_root_id: message.thread_root_id,
        author_id: message.author_id.clone(),
        body_text: plain_text(&message.body),
        mentioned_user_ids,
        has_attachments: message.has_attachments,
        attachment_names,
        created_at: message.created_at,
        edited_at: message.edited_at,
        acl: SearchAcl {
            scope: "channel",
            channel_id: channel.id,
            public: !channel.kind.is_private(),
        },
    }
}

/// Markdown to plain text, good enough for indexing: emphasis, code and
/// heading markers removed, whitespace collapsed.
pub fn plain_text(markdown: &str) -> String {
    markdown
        .lines()
        .map(|line| line.trim_start_matches(['#', '>', ' ']).trim())
        .filter(|line| !line.starts_with("```"))
        .collect::<Vec<_>>()
        .join(" ")
        .replace(['*', '`', '~'], "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Filters of a search, already resolved to ids.
#[derive(Debug, Clone, Default)]
pub struct SearchFilters {
    pub author_ids: Vec<String>,
    pub from: Option<DateTime<Utc>>,
    pub to: Option<DateTime<Utc>>,
    pub has_attachments: Option<bool>,
    /// `Some(true)`: replies only; `Some(false)`: root messages only.
    pub in_threads: Option<bool>,
}

/// One search request, with the conversations the viewer may read.
#[derive(Debug, Clone)]
pub struct SearchRequest {
    pub workspace_id: Uuid,
    pub visible_channel_ids: Vec<Uuid>,
    pub query: String,
    pub filters: SearchFilters,
    /// `(created_at, id)` of the last hit of the previous page.
    pub after: Option<(DateTime<Utc>, Uuid)>,
    pub limit: i64,
}

/// A hit: the message and its highlighted excerpt (HTML-escaped, with
/// `<mark>` around matches).
#[derive(Debug, Clone)]
pub struct SearchHit {
    pub message: MessageRow,
    pub highlight: String,
}

/// A page of hits, newest first.
#[derive(Debug, Clone, Default)]
pub struct SearchPage {
    pub hits: Vec<SearchHit>,
    pub has_next: bool,
}

/// A message search backend.
pub trait MessageSearch: Send + Sync {
    fn search<'a>(
        &'a self,
        request: &'a SearchRequest,
    ) -> BoxFuture<'a, Result<SearchPage, AppError>>;
}

/// Postgres full-text search on `messages.search_tsv` (`simple` config,
/// `websearch_to_tsquery` syntax: words, "phrases", -exclusions, OR).
pub struct PgMessageSearch {
    pub pool: PgPool,
}

/// Escapes HTML and turns the match markers into `<mark>` tags.
pub fn highlight_html(headline: &str) -> String {
    let mut html = String::with_capacity(headline.len() + 16);
    for c in headline.chars() {
        match c {
            '&' => html.push_str("&amp;"),
            '<' => html.push_str("&lt;"),
            '>' => html.push_str("&gt;"),
            '"' => html.push_str("&quot;"),
            '\'' => html.push_str("&#39;"),
            MATCH_START => html.push_str("<mark>"),
            MATCH_END => html.push_str("</mark>"),
            other => html.push(other),
        }
    }
    html
}

impl MessageSearch for PgMessageSearch {
    fn search<'a>(
        &'a self,
        request: &'a SearchRequest,
    ) -> BoxFuture<'a, Result<SearchPage, AppError>> {
        Box::pin(async move {
            #[derive(sqlx::FromRow)]
            struct Row {
                #[sqlx(flatten)]
                message: MessageRow,
                headline: String,
            }
            let options = format!(
                "StartSel={MATCH_START}, StopSel={MATCH_END}, MaxFragments=2, MaxWords=30, MinWords=8"
            );
            let mut rows: Vec<Row> = sqlx::query_as(&format!(
                "SELECT {MESSAGE_COLUMNS},
                        ts_headline('simple', m.body, websearch_to_tsquery('simple', $3), $4) AS headline
                   FROM messages m
                  WHERE m.workspace_id = $1 AND m.channel_id = ANY($2)
                    AND m.deleted_at IS NULL
                    AND m.search_tsv @@ websearch_to_tsquery('simple', $3)
                    AND (cardinality($5::text[]) = 0 OR m.author_id = ANY($5))
                    AND ($6::timestamptz IS NULL OR m.created_at >= $6)
                    AND ($7::timestamptz IS NULL OR m.created_at < $7)
                    AND ($8::boolean IS NULL OR m.has_attachments = $8)
                    AND ($9::boolean IS NULL OR (m.thread_root_id IS NOT NULL) = $9)
                    AND ($10::timestamptz IS NULL OR (m.created_at, m.id) < ($10, $11))
                  ORDER BY m.created_at DESC, m.id DESC
                  LIMIT $12"
            ))
            .bind(request.workspace_id)
            .bind(&request.visible_channel_ids)
            .bind(&request.query)
            .bind(&options)
            .bind(&request.filters.author_ids)
            .bind(request.filters.from)
            .bind(request.filters.to)
            .bind(request.filters.has_attachments)
            .bind(request.filters.in_threads)
            .bind(request.after.map(|(at, _)| at))
            .bind(request.after.map(|(_, id)| id))
            .bind(request.limit + 1)
            .fetch_all(&self.pool)
            .await?;
            let has_next = rows.len() as i64 > request.limit;
            rows.truncate(request.limit as usize);
            Ok(SearchPage {
                hits: rows
                    .into_iter()
                    .map(|row| SearchHit {
                        highlight: highlight_html(&row.headline),
                        message: row.message,
                    })
                    .collect(),
                has_next,
            })
        })
    }
}

/// Search input from GraphQL.
#[derive(Debug, Clone, Default)]
pub struct SearchInput {
    pub workspace_id: Uuid,
    pub query: String,
    pub channel_ids: Vec<Uuid>,
    pub filters: SearchFilters,
}

impl ChatService<'_> {
    /// Ids of the conversations the viewer can read in a workspace: public
    /// channels plus every conversation they are a member of.
    pub async fn visible_channel_ids(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
    ) -> Result<Vec<Uuid>, AppError> {
        Ok(sqlx::query_scalar(
            "SELECT c.id FROM channels c
              WHERE c.workspace_id = $1 AND c.deleted_at IS NULL
                AND (c.kind = 'public' OR EXISTS (
                     SELECT 1 FROM channel_members cm WHERE cm.channel_id = c.id AND cm.user_id = $2))",
        )
        .bind(workspace_id)
        .bind(&viewer.user_id)
        .fetch_all(self.db)
        .await?)
    }

    /// Searches messages the viewer can read.
    pub async fn search_messages(
        &self,
        viewer: &Viewer,
        input: SearchInput,
        after: Option<(DateTime<Utc>, Uuid)>,
        limit: i64,
    ) -> Result<SearchPage, AppError> {
        let query = input.query.trim().to_string();
        if query.is_empty() || query.chars().count() > MAX_QUERY_CHARS {
            return Err(AppError::Validation {
                code: "SEARCH_QUERY_INVALID",
                message: "Search for 1 to 500 characters.".into(),
            });
        }
        self.require(viewer, input.workspace_id, ChatPermission::ChannelsView)
            .await?;
        let mut visible = self.visible_channel_ids(viewer, input.workspace_id).await?;
        if !input.channel_ids.is_empty() {
            visible.retain(|id| input.channel_ids.contains(id));
        }
        if visible.is_empty() {
            return Ok(SearchPage::default());
        }
        let backend = PgMessageSearch {
            pool: self.db.clone(),
        };
        backend
            .search(&SearchRequest {
                workspace_id: input.workspace_id,
                visible_channel_ids: visible,
                query,
                filters: input.filters,
                after,
                limit,
            })
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlights_are_escaped_except_marks() {
        assert_eq!(
            highlight_html("a <b> & \u{E000}deploy\u{E001} \"x\""),
            "a &lt;b&gt; &amp; <mark>deploy</mark> &quot;x&quot;"
        );
    }

    #[test]
    fn plain_text_drops_markdown_markers() {
        assert_eq!(
            plain_text("# Title\n> **bold** and `code`\n```\nfence\n```\n~~gone~~ <@user:ana>"),
            "Title bold and code fence gone <@user:ana>"
        );
    }
}
