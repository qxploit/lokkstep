//! The access module's stable error codes (spec 01, section 8.1). Codes are
//! never renamed once shipped; messages tell the user what to do.

use crate::AppError;

fn invalid(code: &'static str, message: impl Into<String>) -> AppError {
    AppError::Validation {
        code,
        message: message.into(),
    }
}

fn conflict(code: &'static str, message: impl Into<String>) -> AppError {
    AppError::Conflict {
        code,
        message: message.into(),
    }
}

pub fn unknown_permission(name: &str) -> AppError {
    invalid(
        "UNKNOWN_PERMISSION",
        format!("`{name}` is not a known permission (or it is deprecated)."),
    )
}

pub fn permission_scope_mismatch(message: impl Into<String>) -> AppError {
    invalid("PERMISSION_SCOPE_MISMATCH", message)
}

pub fn role_key_taken(key: &str) -> AppError {
    conflict(
        "ROLE_KEY_TAKEN",
        format!("The role key `{key}` is already used in this workspace or by a system role."),
    )
}

pub fn system_role_immutable() -> AppError {
    invalid(
        "SYSTEM_ROLE_IMMUTABLE",
        "System roles cannot be edited or deleted: duplicate the role to customize it.",
    )
}

pub fn role_in_use(count: i64) -> AppError {
    invalid(
        "ROLE_IN_USE",
        format!(
            "The role still has {count} live assignment(s): pass revokeAssignments: true to revoke them and delete the role."
        ),
    )
}

pub fn role_scope_mismatch(message: impl Into<String>) -> AppError {
    invalid("ROLE_SCOPE_MISMATCH", message)
}

pub fn escalation_denied(missing: &[&str]) -> AppError {
    AppError::Validation {
        code: "ESCALATION_DENIED",
        message: format!(
            "You cannot grant permissions you do not hold yourself here: {}.",
            missing.join(", ")
        ),
    }
}

pub fn invalid_scope() -> AppError {
    invalid(
        "INVALID_SCOPE",
        "The scope does not exist, is deleted or belongs to another workspace.",
    )
}

pub fn invalid_principal(message: impl Into<String>) -> AppError {
    invalid("INVALID_PRINCIPAL", message)
}

pub fn assignment_exists() -> AppError {
    conflict(
        "ASSIGNMENT_EXISTS",
        "This role is already granted to this principal at this scope.",
    )
}

pub fn expiry_in_past() -> AppError {
    invalid("EXPIRY_IN_PAST", "The expiry date must be in the future.")
}

pub fn group_handle_taken(handle: &str) -> AppError {
    conflict(
        "GROUP_HANDLE_TAKEN",
        format!("The handle @{handle} is already used by another group or team."),
    )
}

pub fn team_has_content(count: i64) -> AppError {
    invalid(
        "TEAM_HAS_CONTENT",
        format!("The team still owns {count} project(s) or channel(s): move or delete them first."),
    )
}

pub fn department_cycle() -> AppError {
    invalid(
        "DEPARTMENT_CYCLE",
        "A department cannot be moved inside itself or one of its sub-departments.",
    )
}

pub fn reporting_cycle() -> AppError {
    invalid(
        "REPORTING_CYCLE",
        "A position cannot report to itself or to a position that reports to it.",
    )
}

pub fn department_not_empty() -> AppError {
    invalid(
        "DEPARTMENT_NOT_EMPTY",
        "The department still has sub-departments or positions: move or delete them first.",
    )
}

pub fn position_full(max_holders: i32) -> AppError {
    invalid(
        "POSITION_FULL",
        format!(
            "The position allows {max_holders} holder(s) at a time: end a current holding first or pass replaceCurrentHolder: true."
        ),
    )
}

pub fn position_has_holders() -> AppError {
    invalid(
        "POSITION_HAS_HOLDERS",
        "The position has current or future holders: pass endHoldings: true to end them and delete it.",
    )
}

pub fn holding_overlap() -> AppError {
    invalid(
        "HOLDING_OVERLAP",
        "This person already holds this position during part of these dates.",
    )
}

pub fn too_many_items(message: impl Into<String>) -> AppError {
    invalid("TOO_MANY_ITEMS", message)
}

pub fn version_conflict() -> AppError {
    conflict(
        "VERSION_CONFLICT",
        "Someone else changed this in the meantime: reload it and apply your change again.",
    )
}

pub fn already_exists(message: impl Into<String>) -> AppError {
    conflict("ALREADY_EXISTS", message)
}

pub fn invalid_cursor() -> AppError {
    invalid(
        "INVALID_CURSOR",
        "The pagination cursor is not valid for this list.",
    )
}

/// Input that breaks a format rule (name length, key pattern, color...).
pub fn invalid_input(code: &'static str, message: impl Into<String>) -> AppError {
    invalid(code, message)
}

/// Is this database error a unique violation of the named index or
/// constraint?
pub fn is_unique_violation(error: &sqlx::Error, constraint: &str) -> bool {
    matches!(error, sqlx::Error::Database(db) if db.is_unique_violation() && db.constraint() == Some(constraint))
}

/// Is this database error the holding-overlap exclusion constraint?
pub fn is_holding_overlap(error: &sqlx::Error) -> bool {
    matches!(error, sqlx::Error::Database(db)
        if db.code().as_deref() == Some("23P01")
            && db.constraint() == Some("position_holders_no_overlap"))
}
