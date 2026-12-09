//! Mention tokens in message bodies and who they count for.
//!
//! Bodies are Markdown with inline tokens (docs/specs/README.md, "Rich text
//! and mentions"): `<@user:ID>`, `<@group:UUID>`, `<!channel>`, `<!here>`,
//! plus entity links (`<#channel:UUID>`, `<task:UUID>`...) that mention
//! nobody. [`parse_mentions`] reads the tokens (ignoring code spans and code
//! blocks, where a token is just text); [`expand_mentions`] turns them into
//! the list of channel members each message counts as a mention for.
//!
//! The shared rich-text parser of the tasks module (`richtext.rs`) will
//! replace [`parse_mentions`] once merged; the expansion stays here because
//! it is chat-specific.

use std::collections::{BTreeMap, HashMap, HashSet};

use uuid::Uuid;

use super::model::ChannelKind;

/// Tokens found in one body.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedMentions {
    /// `<@user:ID>` ids, in order of first appearance, without duplicates.
    pub users: Vec<String>,
    /// `<@group:UUID>` ids.
    pub groups: Vec<Uuid>,
    /// `<!channel>`: everyone in the conversation.
    pub channel_all: bool,
    /// `<!here>`: everyone in the conversation who is online.
    pub here: bool,
}

impl ParsedMentions {
    /// True when the body uses `<!channel>` or `<!here>`, which need the
    /// `channels:mention_all` permission outside DMs.
    pub fn is_broadcast(&self) -> bool {
        self.channel_all || self.here
    }
}

/// Why a message counts as a mention for someone. Stored in
/// `message_mentions.reason`; when several apply, the most specific wins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MentionReason {
    /// Named directly with `<@user:ID>`.
    User,
    /// Member of a mentioned group.
    Group,
    /// Online during `<!here>`.
    Here,
    /// Member during `<!channel>`.
    Channel,
    /// Every message from someone else in a DM or group DM.
    Dm,
}

impl MentionReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Group => "group",
            Self::Here => "here",
            Self::Channel => "channel",
            Self::Dm => "dm",
        }
    }
}

/// Reads mention tokens from a Markdown body. Tokens inside inline code
/// (`` `<!here>` ``) or fenced code blocks are ignored.
pub fn parse_mentions(body: &str) -> ParsedMentions {
    let mut parsed = ParsedMentions::default();
    let mut in_fence = false;
    for line in body.lines() {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        // Split on backticks: odd segments are inline code.
        for (index, segment) in line.split('`').enumerate() {
            if index % 2 == 0 {
                collect_tokens(segment, &mut parsed);
            }
        }
    }
    parsed
}

/// Adds the tokens of one plain-text segment to `parsed`.
fn collect_tokens(text: &str, parsed: &mut ParsedMentions) {
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('>') else { break };
        let token = &after[..end];
        if token == "!channel" {
            parsed.channel_all = true;
        } else if token == "!here" {
            parsed.here = true;
        } else if let Some(user_id) = token.strip_prefix("@user:") {
            let valid = !user_id.is_empty()
                && user_id.len() <= 128
                && !user_id.contains(|c: char| c.is_whitespace() || c == '<');
            if valid && !parsed.users.iter().any(|u| u == user_id) {
                parsed.users.push(user_id.to_string());
            }
        } else if let Some(group_id) = token.strip_prefix("@group:")
            && let Ok(id) = Uuid::parse_str(group_id)
            && !parsed.groups.contains(&id)
        {
            parsed.groups.push(id);
        }
        rest = &after[end + 1..];
    }
}

/// Facts needed to expand mentions for one message.
pub struct MentionContext<'a> {
    pub author_id: &'a str,
    pub channel_kind: ChannelKind,
    /// Current members of the conversation.
    pub members: &'a [String],
    /// Members online right now, for `<!here>`. `None` when presence is
    /// unknown (Redis down): `<!here>` then counts like `<!channel>`.
    pub online: Option<&'a HashSet<String>>,
    /// Members of each mentioned group. Empty until the groups of the RBAC
    /// module exist.
    pub group_members: &'a HashMap<Uuid, Vec<String>>,
}

/// Who the message counts as a mention for, with the most specific reason.
/// Only members of the conversation, never the author. Sorted by user id.
pub fn expand_mentions(
    parsed: &ParsedMentions,
    context: &MentionContext<'_>,
) -> Vec<(String, MentionReason)> {
    let members: HashSet<&str> = context.members.iter().map(String::as_str).collect();
    let mut reasons: BTreeMap<String, MentionReason> = BTreeMap::new();
    let mut add = |user_id: &str, reason: MentionReason| {
        if user_id == context.author_id || !members.contains(user_id) {
            return;
        }
        reasons
            .entry(user_id.to_string())
            .and_modify(|current| *current = (*current).min(reason))
            .or_insert(reason);
    };

    for user_id in &parsed.users {
        add(user_id, MentionReason::User);
    }
    for group_id in &parsed.groups {
        for user_id in context.group_members.get(group_id).into_iter().flatten() {
            add(user_id, MentionReason::Group);
        }
    }
    if parsed.here {
        for user_id in context.members {
            let online = context.online.is_none_or(|online| online.contains(user_id));
            if online {
                add(user_id, MentionReason::Here);
            }
        }
    }
    if parsed.channel_all {
        for user_id in context.members {
            add(user_id, MentionReason::Channel);
        }
    }
    if context.channel_kind.is_direct() {
        for user_id in context.members {
            add(user_id, MentionReason::Dm);
        }
    }
    reasons.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(values: &[&str]) -> Vec<String> {
        values.iter().map(|v| v.to_string()).collect()
    }

    #[test]
    fn parses_tokens_and_skips_code() {
        let group = Uuid::now_v7();
        let body = format!(
            "Hi <@user:ana> and <@user:ben>, <@user:ana> again. <@group:{group}> <!here>\n\
             `<!channel>` is code\n```\n<@user:carol>\n```\n<#channel:{group}> <task:{group}>"
        );
        let parsed = parse_mentions(&body);
        assert_eq!(parsed.users, ids(&["ana", "ben"]));
        assert_eq!(parsed.groups, vec![group]);
        assert!(parsed.here);
        assert!(!parsed.channel_all, "inside inline code");
        assert!(parsed.is_broadcast());
        assert_eq!(
            parse_mentions("a < b > c <@user:>"),
            ParsedMentions::default()
        );
    }

    #[test]
    fn expansion_covers_direct_group_channel_and_here() {
        let members = ids(&["ana", "ben", "carol", "dan", "author"]);
        let group = Uuid::now_v7();
        let groups = HashMap::from([(group, ids(&["dan", "outsider"]))]);
        let online: HashSet<String> = ["carol".to_string()].into();
        let context = MentionContext {
            author_id: "author",
            channel_kind: ChannelKind::Public,
            members: &members,
            online: Some(&online),
            group_members: &groups,
        };

        let direct = parse_mentions("<@user:ana> <@user:outsider> <@user:author>");
        assert_eq!(
            expand_mentions(&direct, &context),
            vec![("ana".into(), MentionReason::User)],
            "non-members and the author are skipped"
        );

        let mixed = parse_mentions(&format!("<@user:ana> <@group:{group}> <!here>"));
        assert_eq!(
            expand_mentions(&mixed, &context),
            vec![
                ("ana".into(), MentionReason::User),
                ("carol".into(), MentionReason::Here),
                ("dan".into(), MentionReason::Group),
            ]
        );

        let everyone = parse_mentions("<!channel> <@user:ben>");
        assert_eq!(
            expand_mentions(&everyone, &context),
            vec![
                ("ana".into(), MentionReason::Channel),
                ("ben".into(), MentionReason::User),
                ("carol".into(), MentionReason::Channel),
                ("dan".into(), MentionReason::Channel),
            ]
        );
    }

    #[test]
    fn here_without_presence_counts_like_channel() {
        let members = ids(&["ana", "ben", "author"]);
        let context = MentionContext {
            author_id: "author",
            channel_kind: ChannelKind::Private,
            members: &members,
            online: None,
            group_members: &HashMap::new(),
        };
        let expanded = expand_mentions(&parse_mentions("<!here>"), &context);
        assert_eq!(expanded.len(), 2);
    }

    #[test]
    fn every_dm_message_is_a_mention_for_the_others() {
        let members = ids(&["ana", "ben", "carol"]);
        let context = MentionContext {
            author_id: "ana",
            channel_kind: ChannelKind::GroupDm,
            members: &members,
            online: None,
            group_members: &HashMap::new(),
        };
        let expanded = expand_mentions(&parse_mentions("hello <@user:ben>"), &context);
        assert_eq!(
            expanded,
            vec![
                ("ben".into(), MentionReason::User),
                ("carol".into(), MentionReason::Dm),
            ]
        );
    }
}
