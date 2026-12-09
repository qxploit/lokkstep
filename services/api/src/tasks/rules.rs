//! Business rules that need no database: workflow shape, allowed status
//! transitions, sub-task depth and cycle detection for parents and
//! `blocks` relations. The services load the data, these functions decide.

use std::collections::{HashMap, HashSet};

use uuid::Uuid;

use super::model::StatusCategory;
use crate::AppError;

/// Deepest allowed sub-task nesting (a top-level task has depth 0).
pub const MAX_SUBTASK_DEPTH: usize = 5;
/// Most assignees on one task.
pub const MAX_ASSIGNEES: usize = 10;
/// Most tasks in one batch mutation (`updateTasks`, `deleteTasks`...).
pub const MAX_BATCH: usize = 250;
/// Most statuses in one workflow.
pub const MAX_STATUSES: usize = 50;

/// A status as described by a `setWorkflow` call.
#[derive(Debug, Clone, PartialEq)]
pub struct StatusDraft {
    /// Existing status to keep (and rename/recolor), or `None` for a new one.
    pub id: Option<Uuid>,
    pub name: String,
    pub category: StatusCategory,
    pub color: String,
    pub description: String,
    pub is_default: bool,
}

fn validation(code: &'static str, message: impl Into<String>) -> AppError {
    AppError::Validation {
        code,
        message: message.into(),
    }
}

/// Checks a `#rrggbb` colour (lower case, as stored).
pub fn validate_color(raw: &str) -> Result<String, AppError> {
    let color = raw.trim().to_ascii_lowercase();
    let valid = color.len() == 7
        && color.starts_with('#')
        && color[1..].chars().all(|c| c.is_ascii_hexdigit());
    if valid {
        Ok(color)
    } else {
        Err(validation(
            "INVALID_COLOR",
            "Colors are written #rrggbb, for example #4cb782.",
        ))
    }
}

/// Checks a full workflow: names present, unique (case-insensitive) and at
/// most 40 characters, at least one `unstarted`, `completed` and `canceled`
/// status, and exactly one default (`WORKFLOW_INCOMPLETE` otherwise).
pub fn validate_workflow(statuses: &[StatusDraft]) -> Result<(), AppError> {
    if statuses.len() > MAX_STATUSES {
        return Err(validation(
            "TOO_MANY_ITEMS",
            format!("A workflow can have at most {MAX_STATUSES} statuses."),
        ));
    }
    let mut names = HashSet::new();
    for status in statuses {
        let name = status.name.trim();
        if name.is_empty() || name.chars().count() > 40 {
            return Err(validation(
                "INVALID_STATUS_NAME",
                "Status names have 1 to 40 characters.",
            ));
        }
        if !names.insert(name.to_lowercase()) {
            return Err(validation(
                "INVALID_STATUS_NAME",
                format!("Two statuses are named \"{name}\": status names must differ."),
            ));
        }
        validate_color(&status.color)?;
    }
    let has = |category| statuses.iter().any(|s| s.category == category);
    let missing: Vec<&str> = [
        StatusCategory::Unstarted,
        StatusCategory::Completed,
        StatusCategory::Canceled,
    ]
    .into_iter()
    .filter(|category| !has(*category))
    .map(StatusCategory::as_str)
    .collect();
    if !missing.is_empty() {
        return Err(validation(
            "WORKFLOW_INCOMPLETE",
            format!(
                "A workflow needs at least one status in each of these categories: {}.",
                missing.join(", ")
            ),
        ));
    }
    if statuses.iter().filter(|s| s.is_default).count() != 1 {
        return Err(validation(
            "WORKFLOW_INCOMPLETE",
            "Mark exactly one status as the default for new tasks.",
        ));
    }
    Ok(())
}

/// May a task go from `from` to `to`? With no transitions defined, every
/// change is allowed; otherwise only listed pairs. Staying in the same
/// status is always allowed.
pub fn transition_allowed(transitions: &[(Uuid, Uuid)], from: Uuid, to: Uuid) -> bool {
    from == to || transitions.is_empty() || transitions.contains(&(from, to))
}

/// Error for a status change outside the project's transitions.
pub fn transition_not_allowed(from_name: &str, to_name: &str) -> AppError {
    validation(
        "TRANSITION_NOT_ALLOWED",
        format!(
            "This project's workflow does not allow going from \"{from_name}\" to \"{to_name}\"."
        ),
    )
}

/// Checks that making `parent` the parent of `child` keeps the sub-task
/// tree valid. `parent_of` maps each task to its parent (enough of the tree
/// to walk up from `parent`); `subtree_height` is how many levels of
/// sub-tasks `child` already has below it (0 when it has none).
///
/// Errors: `PARENT_CYCLE` when `child` is `parent` or one of its ancestors,
/// `SUBTASK_DEPTH_EXCEEDED` when the deepest descendant would end up deeper
/// than [`MAX_SUBTASK_DEPTH`].
pub fn check_parent(
    parent_of: &HashMap<Uuid, Uuid>,
    child: Uuid,
    parent: Uuid,
    subtree_height: usize,
) -> Result<(), AppError> {
    let mut depth_of_parent = 0;
    let mut current = parent;
    loop {
        if current == child {
            return Err(validation(
                "PARENT_CYCLE",
                "A task cannot be a sub-task of itself or of one of its own sub-tasks.",
            ));
        }
        match parent_of.get(&current) {
            Some(next) => {
                depth_of_parent += 1;
                current = *next;
            }
            None => break,
        }
        if depth_of_parent > MAX_SUBTASK_DEPTH + 1 {
            break; // already too deep; no need to walk further
        }
    }
    if depth_of_parent + 1 + subtree_height > MAX_SUBTASK_DEPTH {
        return Err(validation(
            "SUBTASK_DEPTH_EXCEEDED",
            format!("Sub-tasks can be nested at most {MAX_SUBTASK_DEPTH} levels deep."),
        ));
    }
    Ok(())
}

/// Would a new `blocks` edge `blocker -> blocked` close a cycle? `edges`
/// holds the existing `blocks` edges (source blocks target). True when
/// `blocked` already (transitively) blocks `blocker`, or both are the same.
pub fn would_create_blocking_cycle(edges: &[(Uuid, Uuid)], blocker: Uuid, blocked: Uuid) -> bool {
    if blocker == blocked {
        return true;
    }
    let mut outgoing: HashMap<Uuid, Vec<Uuid>> = HashMap::new();
    for (source, target) in edges {
        outgoing.entry(*source).or_default().push(*target);
    }
    let mut seen = HashSet::new();
    let mut stack = vec![blocked];
    while let Some(task) = stack.pop() {
        if task == blocker {
            return true;
        }
        if seen.insert(task) {
            stack.extend(outgoing.get(&task).into_iter().flatten().copied());
        }
    }
    false
}

/// Error for a `blocks` relation that would close a cycle.
pub fn blocking_cycle() -> AppError {
    validation(
        "BLOCKING_CYCLE",
        "These tasks would block each other in a loop; remove one of the existing blocking relations first.",
    )
}

/// Maps the categories of the source project's status to the first status
/// of the same category in the target workflow (edge case 2), falling back
/// to the target's default status.
pub fn map_status_by_category(
    category: StatusCategory,
    target_statuses: &[(Uuid, StatusCategory, i32, bool)],
) -> Option<Uuid> {
    target_statuses
        .iter()
        .filter(|(_, c, _, _)| *c == category)
        .min_by_key(|(_, _, position, _)| *position)
        .or_else(|| target_statuses.iter().find(|(_, _, _, default)| *default))
        .map(|(id, _, _, _)| *id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(name: &str, category: StatusCategory, is_default: bool) -> StatusDraft {
        StatusDraft {
            id: None,
            name: name.into(),
            category,
            color: "#aabbcc".into(),
            description: String::new(),
            is_default,
        }
    }

    fn standard_workflow() -> Vec<StatusDraft> {
        vec![
            draft("Todo", StatusCategory::Unstarted, true),
            draft("Done", StatusCategory::Completed, false),
            draft("Canceled", StatusCategory::Canceled, false),
        ]
    }

    #[test]
    fn complete_workflows_are_accepted() {
        assert!(validate_workflow(&standard_workflow()).is_ok());
    }

    #[test]
    fn workflows_need_the_three_categories_and_one_default() {
        let mut no_canceled = standard_workflow();
        no_canceled.pop();
        assert_eq!(
            validate_workflow(&no_canceled).unwrap_err().code(),
            "WORKFLOW_INCOMPLETE"
        );
        let mut two_defaults = standard_workflow();
        two_defaults[1].is_default = true;
        assert_eq!(
            validate_workflow(&two_defaults).unwrap_err().code(),
            "WORKFLOW_INCOMPLETE"
        );
        let mut no_default = standard_workflow();
        no_default[0].is_default = false;
        assert_eq!(
            validate_workflow(&no_default).unwrap_err().code(),
            "WORKFLOW_INCOMPLETE"
        );
    }

    #[test]
    fn status_names_are_unique_ignoring_case() {
        let mut duplicate = standard_workflow();
        duplicate.push(draft("done", StatusCategory::Completed, false));
        assert_eq!(
            validate_workflow(&duplicate).unwrap_err().code(),
            "INVALID_STATUS_NAME"
        );
    }

    #[test]
    fn colors_are_checked_and_lower_cased() {
        assert_eq!(validate_color("#AABBCC").unwrap(), "#aabbcc");
        for bad in ["aabbcc", "#abc", "#gggggg", "#aabbccdd"] {
            assert_eq!(validate_color(bad).unwrap_err().code(), "INVALID_COLOR");
        }
    }

    #[test]
    fn transitions_restrict_only_when_defined() {
        let (a, b, c) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        assert!(transition_allowed(&[], a, b));
        let rules = [(a, b)];
        assert!(transition_allowed(&rules, a, b));
        assert!(!transition_allowed(&rules, b, a));
        assert!(!transition_allowed(&rules, a, c));
        assert!(transition_allowed(&rules, c, c), "staying put is a no-op");
    }

    #[test]
    fn parents_cannot_form_cycles() {
        let (a, b, c) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        // c is a child of b, b a child of a.
        let parents = HashMap::from([(c, b), (b, a)]);
        assert_eq!(
            check_parent(&parents, a, c, 2).unwrap_err().code(),
            "PARENT_CYCLE"
        );
        assert_eq!(
            check_parent(&parents, a, a, 0).unwrap_err().code(),
            "PARENT_CYCLE"
        );
        let d = Uuid::now_v7();
        assert!(check_parent(&parents, d, c, 0).is_ok());
    }

    #[test]
    fn sub_task_depth_is_limited() {
        // A chain t0 <- t1 <- ... <- t4: t4 sits at depth 4.
        let chain: Vec<Uuid> = (0..5).map(|_| Uuid::now_v7()).collect();
        let parents: HashMap<Uuid, Uuid> = chain.windows(2).map(|w| (w[1], w[0])).collect();
        let leaf = Uuid::now_v7();
        assert!(check_parent(&parents, leaf, chain[4], 0).is_ok(), "depth 5");
        let error = check_parent(&parents, leaf, chain[4], 1).unwrap_err();
        assert_eq!(error.code(), "SUBTASK_DEPTH_EXCEEDED");
    }

    #[test]
    fn blocking_cycles_are_detected() {
        let (a, b, c, d) = (
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
        );
        let edges = [(a, b), (b, c)];
        assert!(
            would_create_blocking_cycle(&edges, c, a),
            "c -> a closes a -> b -> c"
        );
        assert!(would_create_blocking_cycle(&edges, b, a));
        assert!(would_create_blocking_cycle(&edges, a, a));
        assert!(
            !would_create_blocking_cycle(&edges, a, c),
            "a -> c is a shortcut, not a loop"
        );
        assert!(!would_create_blocking_cycle(&edges, d, a));
    }

    #[test]
    fn statuses_map_by_category_then_default() {
        let (todo, doing, done) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        let target = [
            (todo, StatusCategory::Unstarted, 0, true),
            (doing, StatusCategory::Started, 2, false),
            (done, StatusCategory::Completed, 3, false),
        ];
        assert_eq!(
            map_status_by_category(StatusCategory::Started, &target),
            Some(doing)
        );
        assert_eq!(
            map_status_by_category(StatusCategory::Backlog, &target),
            Some(todo)
        );
    }
}
