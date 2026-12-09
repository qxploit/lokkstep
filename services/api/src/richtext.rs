//! Rich text tokens shared by every module that stores Markdown (task
//! descriptions, comments, chat messages).
//!
//! Mentions and entity links live inside the Markdown as inline tokens, so
//! they survive copy and paste between modules and always render with the
//! target's current name (spec README, "Rich text and mentions"):
//!
//! | Token | Meaning |
//! | --- | --- |
//! | `<@user:USER_ID>` | a person |
//! | `<@group:UUID>` | every member of a group |
//! | `<#channel:UUID>` | a chat channel |
//! | `<task:UUID>`, `<project:UUID>`, `<doc:UUID>`, `<message:UUID>` | entity links |
//! | `<!channel>`, `<!here>` | chat broadcasts |
//!
//! [`parse_tokens`] finds them; malformed tokens are left alone as plain
//! text, and so is anything inside inline code or a fenced code block (a
//! token there is an example, not a mention). Every module (tasks, chat)
//! reads mentions through this parser.
//! [`find_identifier_candidates`] and [`replace_identifiers`] turn plain
//! `ENG-123` identifiers into `<task:UUID>` tokens once the caller has
//! resolved them, so API clients get the same behaviour as the composer.

use std::collections::HashMap;

use uuid::Uuid;

/// What a token points at. The names match the Postgres enum
/// `mention_target_kind` (see [`MentionTarget::kind_name`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum MentionTarget {
    User(String),
    Group(Uuid),
    Task(Uuid),
    Project(Uuid),
    Doc(Uuid),
    Channel(Uuid),
    Message(Uuid),
    /// `<!channel>`: everyone in the channel.
    ChannelAll,
    /// `<!here>`: everyone in the channel who is online.
    Here,
}

impl MentionTarget {
    /// Value of `entity_mentions.target_kind`.
    pub fn kind_name(&self) -> &'static str {
        match self {
            Self::User(_) => "user",
            Self::Group(_) => "group",
            Self::Task(_) => "task",
            Self::Project(_) => "project",
            Self::Doc(_) => "doc",
            Self::Channel(_) => "channel",
            Self::Message(_) => "message",
            Self::ChannelAll => "channel_all",
            Self::Here => "here",
        }
    }

    /// Value of `entity_mentions.target_id` (`None` for broadcasts).
    pub fn target_id(&self) -> Option<String> {
        match self {
            Self::User(id) => Some(id.clone()),
            Self::Group(id)
            | Self::Task(id)
            | Self::Project(id)
            | Self::Doc(id)
            | Self::Channel(id)
            | Self::Message(id) => Some(id.to_string()),
            Self::ChannelAll | Self::Here => None,
        }
    }
}

/// Longest user id accepted inside `<@user:...>` (FusionAuth ids are UUIDs,
/// bot ids are `bot_<uuid>`; the margin keeps odd ids working).
const MAX_USER_ID_CHARS: usize = 128;

/// Every well-formed token of `text`, in order of appearance, without
/// duplicates. Anything that looks like a token but is malformed (unknown
/// kind, bad UUID) is ignored: it stays in the text as typed. Tokens inside
/// inline code or fenced code blocks are text too.
pub fn parse_tokens(text: &str) -> Vec<MentionTarget> {
    let mut found = Vec::new();
    let mut position = 0;
    for (code_start, code_end) in code_ranges(text) {
        collect_tokens(&text[position..code_start], &mut found);
        position = code_end;
    }
    collect_tokens(&text[position..], &mut found);
    found
}

/// Adds the tokens of a text without code to `found` (no duplicates).
fn collect_tokens(text: &str, found: &mut Vec<MentionTarget>) {
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('>') else { break };
        let inner = &after[..end];
        match parse_token_body(inner) {
            Some(target) => {
                if !found.contains(&target) {
                    found.push(target);
                }
                rest = &after[end + 1..];
            }
            // Not a token: continue right after this '<' so a real token
            // starting inside the bogus one is still found.
            None => rest = after,
        }
    }
}

/// End (exclusive) of the code span opened by the backtick run at `start`:
/// the same run of backticks closes it (one for inline code, three for a
/// fenced block). An unclosed span runs to the end of the text.
fn code_span_end(text: &str, start: usize) -> usize {
    let run = text.as_bytes()[start..]
        .iter()
        .take_while(|b| **b == b'`')
        .count();
    let fence = &text[start..start + run];
    let search_from = start + run;
    text[search_from..]
        .find(fence)
        .map_or(text.len(), |offset| search_from + offset + run)
}

/// Byte ranges of inline code and fenced code blocks, in order.
fn code_ranges(text: &str) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut index = 0;
    while let Some(offset) = text[index..].find('`') {
        let start = index + offset;
        let end = code_span_end(text, start);
        ranges.push((start, end));
        index = end;
    }
    ranges
}

/// Parses the text between `<` and `>`.
fn parse_token_body(inner: &str) -> Option<MentionTarget> {
    match inner {
        "!channel" => return Some(MentionTarget::ChannelAll),
        "!here" => return Some(MentionTarget::Here),
        _ => {}
    }
    let (kind, id) = inner.split_once(':')?;
    let uuid = || Uuid::parse_str(id).ok();
    match kind {
        "@user" => {
            let valid = !id.is_empty()
                && id.chars().count() <= MAX_USER_ID_CHARS
                && id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '|'));
            valid.then(|| MentionTarget::User(id.to_string()))
        }
        "@group" => uuid().map(MentionTarget::Group),
        "#channel" => uuid().map(MentionTarget::Channel),
        "task" => uuid().map(MentionTarget::Task),
        "project" => uuid().map(MentionTarget::Project),
        "doc" => uuid().map(MentionTarget::Doc),
        "message" => uuid().map(MentionTarget::Message),
        _ => None,
    }
}

/// Users mentioned directly with `<@user:...>`.
pub fn mentioned_user_ids(text: &str) -> Vec<String> {
    parse_tokens(text)
        .into_iter()
        .filter_map(|target| match target {
            MentionTarget::User(id) => Some(id),
            _ => None,
        })
        .collect()
}

/// A plain-text task identifier (`ENG-123`) found in a text.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct IdentifierCandidate {
    /// Project key in upper case, as typed.
    pub project_key: String,
    pub number: i64,
}

/// Byte ranges that must not be rewritten: inline code (between backticks),
/// fenced code blocks and existing tokens.
fn protected_ranges(text: &str) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'`' => {
                let end = code_span_end(text, index);
                ranges.push((index, end));
                index = end;
            }
            b'<' => {
                if let Some(offset) = text[index..].find('>') {
                    let end = index + offset + 1;
                    if parse_token_body(&text[index + 1..end - 1]).is_some() {
                        ranges.push((index, end));
                        index = end;
                        continue;
                    }
                }
                index += 1;
            }
            _ => index += 1,
        }
    }
    ranges
}

/// Finds `KEY-123` identifiers outside code and tokens. A key is an upper
/// case letter followed by 1 to 9 upper case letters or digits (the project
/// key rule), standing alone as a word.
fn scan_identifiers(text: &str) -> Vec<(usize, usize, IdentifierCandidate)> {
    let protected = protected_ranges(text);
    let is_protected = |position: usize| {
        protected
            .iter()
            .any(|(start, end)| position >= *start && position < *end)
    };
    let bytes = text.as_bytes();
    let mut found = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        let at_word_start = index == 0 || !is_word_byte(bytes[index - 1]);
        if !(at_word_start && bytes[index].is_ascii_uppercase()) || is_protected(index) {
            index += 1;
            continue;
        }
        let key_len = bytes[index..]
            .iter()
            .take_while(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
            .count();
        let dash = index + key_len;
        let digits = bytes.get(dash + 1..).map_or(0, |tail| {
            tail.iter().take_while(|b| b.is_ascii_digit()).count()
        });
        let end = dash + 1 + digits;
        let valid = (2..=10).contains(&key_len)
            && bytes.get(dash) == Some(&b'-')
            && (1..=18).contains(&digits)
            && bytes.get(end).is_none_or(|b| !is_word_byte(*b));
        if valid && let Ok(number) = text[dash + 1..end].parse::<i64>() {
            found.push((
                index,
                end,
                IdentifierCandidate {
                    project_key: text[index..dash].to_string(),
                    number,
                },
            ));
            index = end;
        } else {
            index += key_len.max(1);
        }
    }
    found
}

fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'
}

/// Distinct task identifiers typed as plain text, for the caller to resolve.
pub fn find_identifier_candidates(text: &str) -> Vec<IdentifierCandidate> {
    let mut candidates = Vec::new();
    for (_, _, candidate) in scan_identifiers(text) {
        if !candidates.contains(&candidate) {
            candidates.push(candidate);
        }
    }
    candidates
}

/// Replaces every resolved identifier with its `<task:UUID>` token.
/// Identifiers missing from `resolved` (unknown or not visible) stay as typed.
pub fn replace_identifiers(text: &str, resolved: &HashMap<IdentifierCandidate, Uuid>) -> String {
    if resolved.is_empty() {
        return text.to_string();
    }
    let mut output = String::with_capacity(text.len());
    let mut copied_up_to = 0;
    for (start, end, candidate) in scan_identifiers(text) {
        if let Some(task_id) = resolved.get(&candidate) {
            output.push_str(&text[copied_up_to..start]);
            output.push_str(&format!("<task:{task_id}>"));
            copied_up_to = end;
        }
    }
    output.push_str(&text[copied_up_to..]);
    output
}

/// Plain-text excerpt of a Markdown text for previews (notifications,
/// backlinks): tokens are kept as typed, whitespace collapsed, cut to
/// `max_chars` characters with an ellipsis.
pub fn excerpt(text: &str, max_chars: usize) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= max_chars {
        return collapsed;
    }
    let mut cut: String = collapsed
        .chars()
        .take(max_chars.saturating_sub(1))
        .collect();
    cut.push('…');
    cut
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_token_kind_is_parsed() {
        let id = Uuid::now_v7();
        let text = format!(
            "<@user:abc-1> <@group:{id}> <#channel:{id}> <task:{id}> <project:{id}> \
             <doc:{id}> <message:{id}> <!channel> <!here>"
        );
        let kinds: Vec<_> = parse_tokens(&text).iter().map(|t| t.kind_name()).collect();
        assert_eq!(
            kinds,
            [
                "user",
                "group",
                "channel",
                "task",
                "project",
                "doc",
                "message",
                "channel_all",
                "here"
            ]
        );
    }

    #[test]
    fn malformed_tokens_stay_text_and_duplicates_are_dropped() {
        let id = Uuid::now_v7();
        let text =
            format!("<task:nope> <unknown:{id}> <@user:> <b>bold</b> <task:{id}> <task:{id}>");
        assert_eq!(parse_tokens(&text), vec![MentionTarget::Task(id)]);
        // A token starting inside something that is not one is still found.
        assert_eq!(
            parse_tokens("a < b <@user:ana>"),
            vec![MentionTarget::User("ana".into())]
        );
        assert!(parse_tokens("no tokens < here").is_empty());
    }

    #[test]
    fn tokens_in_code_are_text() {
        let text = "Ping <@user:ana>, not `<@user:bob>` nor
```
<!channel>
```
but <!here>";
        assert_eq!(
            parse_tokens(text),
            vec![MentionTarget::User("ana".into()), MentionTarget::Here]
        );
        // An unclosed code span hides the rest of the text.
        assert!(parse_tokens("`<@user:ana>").is_empty());
    }

    #[test]
    fn mentioned_users_are_listed_once() {
        assert_eq!(
            mentioned_user_ids("<@user:ana> hi <@user:bob> <@user:ana>"),
            vec!["ana", "bob"]
        );
    }

    #[test]
    fn identifiers_are_found_outside_code_and_tokens() {
        let text = "Fix ENG-12 and OPS-3, not `ENG-99` nor eng-4 nor XENG-1x nor A-1.";
        let candidates = find_identifier_candidates(text);
        assert_eq!(
            candidates,
            vec![
                IdentifierCandidate {
                    project_key: "ENG".into(),
                    number: 12
                },
                IdentifierCandidate {
                    project_key: "OPS".into(),
                    number: 3
                },
            ]
        );
        assert!(find_identifier_candidates("```\nENG-1\n```").is_empty());
    }

    #[test]
    fn resolved_identifiers_become_tokens() {
        let id = Uuid::now_v7();
        let mut resolved = HashMap::new();
        resolved.insert(
            IdentifierCandidate {
                project_key: "ENG".into(),
                number: 12,
            },
            id,
        );
        assert_eq!(
            replace_identifiers("see ENG-12 and ENG-13.", &resolved),
            format!("see <task:{id}> and ENG-13.")
        );
        assert_eq!(replace_identifiers("ENG-12", &HashMap::new()), "ENG-12");
    }

    #[test]
    fn excerpts_are_short_and_single_line() {
        assert_eq!(excerpt("a\n\n b   c", 10), "a b c");
        assert_eq!(excerpt("abcdefghijkl", 5), "abcd…");
    }
}
