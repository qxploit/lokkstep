//! Pure chat rules: validation and normalisation of names, bodies, emoji
//! and DM identities, plus the read-state arithmetic. No I/O here, so every
//! rule is unit tested next to its code.

use crate::AppError;

/// Longest message body, in bytes (also a CHECK on `messages.body`).
pub const MAX_BODY_BYTES: usize = 40_000;
/// Attachments per message.
pub const MAX_ATTACHMENTS_PER_MESSAGE: usize = 20;
/// Distinct emoji per message.
pub const MAX_DISTINCT_REACTIONS: i64 = 50;
/// People in a group DM, the viewer included.
pub const MAX_GROUP_DM_PARTICIPANTS: usize = 16;
/// Users added to a channel in one call.
pub const MAX_MEMBERS_PER_CALL: usize = 500;
/// Unread counts are exact up to this value; 100 means "99+".
pub const UNREAD_COUNT_CAP: i64 = 100;
/// Longest channel name, in characters (also in the CHECK pattern).
pub const MAX_CHANNEL_NAME_CHARS: usize = 80;

fn validation(code: &'static str, message: impl Into<String>) -> AppError {
    AppError::Validation {
        code,
        message: message.into(),
    }
}

// ---------------------------------------------------------------- channels

/// Turns what someone typed into a channel name: trims, drops a leading
/// `#`, lowercases and replaces spaces with `-` ("Design Team" ->
/// "design-team"). The result still has to pass [`validate_channel_name`].
pub fn normalize_channel_name(raw: &str) -> String {
    raw.trim()
        .trim_start_matches('#')
        .trim()
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("-")
}

/// Checks the stored channel name pattern `^[a-z0-9][a-z0-9_-]{0,79}$`.
pub fn validate_channel_name(name: &str) -> Result<(), AppError> {
    let mut characters = name.chars();
    let first_ok = characters
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    let rest_ok =
        characters.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
    if first_ok && rest_ok && name.len() <= MAX_CHANNEL_NAME_CHARS {
        Ok(())
    } else {
        Err(validation(
            "INVALID_CHANNEL_NAME",
            "Channel names use lowercase letters, digits, '-' and '_', start with a letter or digit, and have at most 80 characters.",
        ))
    }
}

/// Checks a topic (at most 250 characters) or a description (at most 1000).
pub fn validate_channel_text(
    field: &str,
    value: &str,
    max_chars: usize,
) -> Result<String, AppError> {
    let value = value.trim();
    if value.chars().count() > max_chars {
        return Err(AppError::BadRequest(format!(
            "The channel {field} can have at most {max_chars} characters."
        )));
    }
    Ok(value.to_string())
}

/// Participants of a DM or group DM: the viewer plus the given users,
/// deduplicated and sorted, so the same people always give the same key.
pub fn dm_participants(viewer_id: &str, others: &[String]) -> Vec<String> {
    let mut ids: Vec<String> = others
        .iter()
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
        .chain(std::iter::once(viewer_id.to_string()))
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

/// `dm_key` of a set of sorted participants: their ids joined with ','.
pub fn dm_key(participants: &[String]) -> String {
    participants.join(",")
}

// ---------------------------------------------------------------- messages

/// Checks a message body: at most 40,000 bytes, and not blank unless the
/// message carries attachments.
pub fn validate_body(body: &str, attachment_count: usize) -> Result<(), AppError> {
    if body.len() > MAX_BODY_BYTES {
        return Err(validation(
            "MESSAGE_TOO_LONG",
            "This message is longer than 40,000 bytes: split it or attach it as a file.",
        ));
    }
    if body.trim().is_empty() && attachment_count == 0 {
        return Err(validation(
            "EMPTY_MESSAGE",
            "Write something or attach a file.",
        ));
    }
    if attachment_count > MAX_ATTACHMENTS_PER_MESSAGE {
        return Err(validation(
            "TOO_MANY_ATTACHMENTS",
            "A message can carry at most 20 attachments.",
        ));
    }
    Ok(())
}

// ------------------------------------------------------------------- emoji

/// Shortcodes accepted as reactions besides Unicode emoji. A fixed built-in
/// set: custom emoji are out of scope for this version.
pub const BUILT_IN_SHORTCODES: &[&str] = &[
    "+1",
    "-1",
    "thumbsup",
    "thumbsdown",
    "heart",
    "smile",
    "laughing",
    "joy",
    "tada",
    "eyes",
    "rocket",
    "fire",
    "clap",
    "pray",
    "ok_hand",
    "wave",
    "raised_hands",
    "muscle",
    "thinking_face",
    "white_check_mark",
    "heavy_check_mark",
    "x",
    "warning",
    "star",
    "100",
    "sparkles",
    "bug",
    "hourglass",
    "memo",
    "bulb",
    "question",
    "exclamation",
    "slightly_smiling_face",
    "cry",
    "sob",
    "rage",
    "party_popper",
    "handshake",
    "point_up",
    "see_no_evil",
];

/// Normalises a reaction: Unicode emoji have their variation selectors
/// removed (so "👍" and "👍︎" count as one), shortcodes are lowercased.
/// Fails with INVALID_EMOJI for anything else.
pub fn normalize_emoji(raw: &str) -> Result<String, AppError> {
    let invalid = || {
        validation(
            "INVALID_EMOJI",
            "Reactions are a Unicode emoji or a built-in :shortcode:.",
        )
    };
    let raw = raw.trim();
    if let Some(code) = raw.strip_prefix(':').and_then(|r| r.strip_suffix(':')) {
        let code = code.to_ascii_lowercase();
        return if BUILT_IN_SHORTCODES.contains(&code.as_str()) {
            Ok(format!(":{code}:"))
        } else {
            Err(invalid())
        };
    }
    let stripped: String = raw
        .chars()
        .filter(|c| !matches!(*c, '\u{FE0E}' | '\u{FE0F}'))
        .collect();
    if stripped.is_empty() || stripped.chars().count() > 16 || !is_emoji_sequence(&stripped) {
        return Err(invalid());
    }
    Ok(stripped)
}

/// True for code points that are emoji on their own.
fn is_emoji_base(c: char) -> bool {
    matches!(
        c as u32,
        0x1F000..=0x1FAFF   // pictographs, emoticons, transport, flags, skin tones...
            | 0x2600..=0x27BF // misc symbols and dingbats
            | 0x2B00..=0x2BFF // arrows and stars (⭐, ⬆)
            | 0x2190..=0x21FF // arrows
            | 0x2300..=0x23FF // technical (⌛, ⏰)
            | 0x25A0..=0x25FF // geometric shapes
            | 0x2934 | 0x2935 | 0x3030 | 0x303D | 0x3297 | 0x3299
            | 0x00A9 | 0x00AE | 0x203C | 0x2049 | 0x2122 | 0x2139 | 0x24C2
    )
}

/// True when `text` (variation selectors already removed) is one emoji or a
/// short sequence of them: zero-width joiners, tags (subdivision flags) and
/// keycaps ("1⃣") are allowed between emoji, letters and plain digits are not.
fn is_emoji_sequence(text: &str) -> bool {
    let characters: Vec<char> = text.chars().collect();
    let mut has_base = false;
    for (index, &c) in characters.iter().enumerate() {
        let keycap_base =
            matches!(c, '0'..='9' | '#' | '*') && characters.get(index + 1) == Some(&'\u{20E3}');
        let allowed = is_emoji_base(c)
            || keycap_base
            || c == '\u{200D}'                          // zero-width joiner
            || c == '\u{20E3}'                          // combining keycap
            || ('\u{E0020}'..='\u{E007F}').contains(&c); // tag characters
        if !allowed {
            return false;
        }
        has_base |= is_emoji_base(c) || keycap_base;
    }
    has_base
}

// -------------------------------------------------------------- read state

/// New `last_read_seq` after "mark read up to `requested`": never goes
/// backwards and never past the channel's last message.
pub fn read_seq_after_mark_read(current: i64, requested: i64, channel_last_seq: i64) -> i64 {
    current.max(requested.min(channel_last_seq)).max(0)
}

/// New `last_read_seq` after "mark unread from `seq`": everything before
/// `seq` stays read, `seq` itself becomes the first unread message.
pub fn read_seq_after_mark_unread(seq: i64, channel_last_seq: i64) -> i64 {
    (seq - 1).clamp(0, channel_last_seq)
}

/// True when the member has read everything, so the mention counter can be
/// reset without counting.
pub fn has_read_everything(last_read_seq: i64, channel_last_seq: i64) -> bool {
    last_read_seq >= channel_last_seq
}

// -------------------------------------------------------------- uploads

/// Content types refused for uploads (executables and installers).
pub const BLOCKED_CONTENT_TYPES: &[&str] = &[
    "application/x-msdownload",
    "application/x-msdos-program",
    "application/x-dosexec",
    "application/x-executable",
    "application/vnd.microsoft.portable-executable",
    "application/x-msi",
    "application/x-ms-installer",
];

/// File extensions refused for uploads, whatever content type is declared.
pub const BLOCKED_EXTENSIONS: &[&str] = &[
    "exe", "msi", "bat", "cmd", "com", "scr", "ps1", "vbs", "dll", "pif", "cpl",
];

/// True when an upload must be refused with CONTENT_TYPE_BLOCKED.
pub fn is_blocked_upload(filename: &str, content_type: &str) -> bool {
    let content_type = content_type.trim().to_ascii_lowercase();
    let extension = filename
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .unwrap_or_default();
    BLOCKED_CONTENT_TYPES.contains(&content_type.as_str())
        || BLOCKED_EXTENSIONS.contains(&extension.as_str())
}

/// File name safe to use inside a storage key: ASCII letters, digits, '.',
/// '-' and '_' only (others become '_'), no leading dot, at most 100
/// characters. The original name is kept separately for display.
pub fn safe_file_name(filename: &str) -> String {
    let cleaned: String = filename
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .take(100)
        .collect();
    let cleaned = cleaned.trim_start_matches('.').to_string();
    if cleaned.is_empty() || cleaned.chars().all(|c| c == '_' || c == '.') {
        "file".to_string()
    } else {
        cleaned
    }
}

/// Content types a browser must never render inline from our origin
/// (scripts could run): always served as downloads.
pub fn must_download(content_type: &str) -> bool {
    let content_type = content_type.to_ascii_lowercase();
    content_type.contains("svg")
        || content_type.contains("html")
        || content_type.contains("xml")
        || content_type.contains("javascript")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_names_are_normalised_then_validated() {
        assert_eq!(normalize_channel_name("  #Design Team "), "design-team");
        assert_eq!(normalize_channel_name("OPS"), "ops");
        for good in ["general", "a", "team_2026", "x-y", &"a".repeat(80)] {
            assert!(validate_channel_name(good).is_ok(), "{good}");
        }
        for bad in [
            "",
            "-ops",
            "_x",
            "Ops",
            "design team",
            "été",
            &"a".repeat(81),
        ] {
            assert_eq!(
                validate_channel_name(bad).unwrap_err().code(),
                "INVALID_CHANNEL_NAME",
                "{bad}"
            );
        }
    }

    #[test]
    fn dm_keys_are_sorted_deduplicated_and_include_the_viewer() {
        let participants = dm_participants("bob", &["carol".into(), "ana".into(), "bob".into()]);
        assert_eq!(participants, vec!["ana", "bob", "carol"]);
        assert_eq!(dm_key(&participants), "ana,bob,carol");
        // Same people in another order: same key.
        let again = dm_participants("carol", &["bob".into(), "ana".into(), "ana".into()]);
        assert_eq!(dm_key(&again), "ana,bob,carol");
        // Notes to self.
        assert_eq!(dm_key(&dm_participants("ana", &[])), "ana");
        assert_eq!(
            dm_key(&dm_participants("ana", &["ana".into(), " ".into()])),
            "ana"
        );
    }

    #[test]
    fn bodies_have_limits() {
        assert!(validate_body("hi", 0).is_ok());
        assert!(validate_body("", 1).is_ok());
        assert_eq!(
            validate_body("  \n", 0).unwrap_err().code(),
            "EMPTY_MESSAGE"
        );
        assert_eq!(
            validate_body(&"é".repeat(20_001), 0).unwrap_err().code(),
            "MESSAGE_TOO_LONG"
        );
        assert!(validate_body(&"a".repeat(MAX_BODY_BYTES), 0).is_ok());
        assert_eq!(
            validate_body("x", 21).unwrap_err().code(),
            "TOO_MANY_ATTACHMENTS"
        );
    }

    #[test]
    fn emoji_are_normalised() {
        assert_eq!(normalize_emoji("👍").unwrap(), "👍");
        assert_eq!(normalize_emoji("👍\u{FE0E}").unwrap(), "👍");
        assert_eq!(normalize_emoji("❤️").unwrap(), "❤");
        assert_eq!(normalize_emoji("👍🏽").unwrap(), "👍🏽");
        assert_eq!(normalize_emoji("👩‍💻").unwrap(), "👩‍💻");
        assert_eq!(normalize_emoji("1️⃣").unwrap(), "1⃣");
        assert_eq!(normalize_emoji("🇫🇷").unwrap(), "🇫🇷");
        assert_eq!(normalize_emoji(":TADA:").unwrap(), ":tada:");
        for bad in [
            "",
            "a",
            "ok",
            "1",
            ":not_a_code:",
            "👍a",
            "<script>",
            &"👍".repeat(17),
        ] {
            assert_eq!(
                normalize_emoji(bad).unwrap_err().code(),
                "INVALID_EMOJI",
                "{bad}"
            );
        }
    }

    #[test]
    fn mark_read_is_monotonic_and_bounded() {
        assert_eq!(read_seq_after_mark_read(5, 3, 10), 5, "never backwards");
        assert_eq!(read_seq_after_mark_read(5, 8, 10), 8);
        assert_eq!(read_seq_after_mark_read(5, 99, 10), 10, "not past the end");
        assert_eq!(read_seq_after_mark_read(0, -4, 10), 0);
    }

    #[test]
    fn mark_unread_moves_back_to_just_before_the_message() {
        assert_eq!(read_seq_after_mark_unread(7, 10), 6);
        assert_eq!(read_seq_after_mark_unread(1, 10), 0);
        assert_eq!(read_seq_after_mark_unread(0, 10), 0);
        assert_eq!(read_seq_after_mark_unread(50, 10), 10);
        assert!(has_read_everything(10, 10));
        assert!(!has_read_everything(9, 10));
    }

    #[test]
    fn uploads_are_checked_and_names_made_safe() {
        assert!(is_blocked_upload("setup.EXE", "application/octet-stream"));
        assert!(is_blocked_upload("x.bin", "application/x-msdownload"));
        assert!(!is_blocked_upload("report.pdf", "application/pdf"));
        assert_eq!(
            safe_file_name("Rapport été 2026.pdf"),
            "Rapport__t__2026.pdf"
        );
        assert_eq!(safe_file_name("../../etc/passwd"), "_.._etc_passwd");
        assert_eq!(safe_file_name("..."), "file");
        assert_eq!(safe_file_name("日本"), "file");
        assert!(must_download("image/svg+xml"));
        assert!(must_download("text/html; charset=utf-8"));
        assert!(!must_download("image/png"));
    }
}
