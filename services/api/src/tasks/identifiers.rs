//! Project keys and task identifiers (`ENG-123`).
//!
//! An identifier is `{project.key}-{task.number}`. Numbers come from
//! `projects.next_task_number` and are never reused. When a task moves to
//! another project, or a project key is renamed, the old identifier is kept
//! in `task_identifier_aliases` so links keep working (user story U15).
//! Identifiers are display values and lookup keys only: storage always
//! references tasks by UUID.

use crate::AppError;

/// Longest project key (also enforced by a CHECK constraint).
pub const MAX_KEY_CHARS: usize = 10;

/// Checks and normalises a project key: 2 to 10 characters, an upper case
/// ASCII letter then letters or digits (`^[A-Z][A-Z0-9]{1,9}$`). Lower case
/// input is upper-cased so "eng" works like "ENG".
pub fn validate_project_key(raw: &str) -> Result<String, AppError> {
    let key = raw.trim().to_ascii_uppercase();
    let mut chars = key.chars();
    let valid = (2..=MAX_KEY_CHARS).contains(&key.len())
        && chars.next().is_some_and(|c| c.is_ascii_uppercase())
        && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
    if valid {
        Ok(key)
    } else {
        Err(AppError::Validation {
            code: "INVALID_PROJECT_KEY",
            message: "A project key has 2 to 10 characters: a letter, then letters or digits (for example ENG or WEB2).".into(),
        })
    }
}

/// Formats a task identifier.
pub fn format_identifier(project_key: &str, number: i64) -> String {
    format!("{project_key}-{number}")
}

/// Splits `ENG-123` (any case, surrounding spaces ignored) into the key and
/// the number. `None` when it cannot be an identifier.
pub fn parse_identifier(raw: &str) -> Option<(String, i64)> {
    let (key, number) = raw.trim().rsplit_once('-')?;
    let key = validate_project_key(key).ok()?;
    if number.is_empty() || !number.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let number: i64 = number.parse().ok()?;
    (number > 0).then_some((key, number))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_upper_cased_and_checked() {
        assert_eq!(validate_project_key(" eng ").unwrap(), "ENG");
        assert_eq!(validate_project_key("WEB2").unwrap(), "WEB2");
        for bad in ["E", "2EN", "EN-G", "ABCDEFGHIJK", "", "ÉNG"] {
            assert_eq!(
                validate_project_key(bad).unwrap_err().code(),
                "INVALID_PROJECT_KEY",
                "{bad:?}"
            );
        }
    }

    #[test]
    fn identifiers_round_trip() {
        assert_eq!(format_identifier("ENG", 123), "ENG-123");
        assert_eq!(parse_identifier("ENG-123"), Some(("ENG".into(), 123)));
        assert_eq!(parse_identifier(" eng-7 "), Some(("ENG".into(), 7)));
    }

    #[test]
    fn malformed_identifiers_are_rejected() {
        for bad in [
            "ENG", "ENG-", "ENG-0", "ENG--1", "ENG-1a", "-12", "E-1", "ENG-+1",
        ] {
            assert_eq!(parse_identifier(bad), None, "{bad:?}");
        }
    }
}
