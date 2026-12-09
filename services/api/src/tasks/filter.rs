//! Filter AST v1 and display options v1 (spec sections 7.3 and 7.4).
//!
//! Saved views store a filter as JSON and `TaskQueryInput.filter` accepts
//! the same shape:
//!
//! ```json
//! { "v": 1, "op": "and", "conditions": [
//!     { "field": "assignee", "cmp": "in", "value": ["@me"] },
//!     { "op": "or", "conditions": [ ... ] } ] }
//! ```
//!
//! [`parse_filter`] validates it (depth 4, 50 conditions, 100 values per
//! condition; `INVALID_FILTER` with a JSON pointer to the faulty node) into
//! a [`FilterNode`] tree, and [`FilterNode::push_sql`] compiles the tree to
//! a SQL predicate. Field names and comparators only ever come from the
//! whitelists below; every value is a bound parameter. The predicate
//! expects the task as `t` and its project as `p`.
//!
//! Unknown ids are kept (they match nothing) so a view survives a deleted
//! label or status.

use chrono::{Datelike, Duration, NaiveDate};
use serde_json::Value;
use sqlx::{Postgres, QueryBuilder};
use uuid::Uuid;

use crate::AppError;

/// Deepest nesting of groups (the root group is depth 1).
pub const MAX_DEPTH: usize = 4;
/// Most conditions in one filter, all groups included.
pub const MAX_CONDITIONS: usize = 50;
/// Most values in one condition.
pub const MAX_VALUES: usize = 100;

/// What a filter needs from the request to resolve `@me` and relative dates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilterContext {
    pub viewer_id: String,
    /// Today in the viewer's time zone.
    pub today: NaiveDate,
    /// IANA time zone name used to turn timestamps into dates (`UTC` when
    /// the client did not send one).
    pub time_zone: String,
}

/// How the conditions of a group combine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupOp {
    And,
    Or,
}

/// A validated filter tree.
#[derive(Debug, Clone, PartialEq)]
pub enum FilterNode {
    Group {
        op: GroupOp,
        conditions: Vec<FilterNode>,
    },
    Condition(Condition),
}

/// One validated condition.
#[derive(Debug, Clone, PartialEq)]
pub enum Condition {
    /// `project` / `status` / `label` / `parent` / `team`: id lists.
    Ids {
        field: IdField,
        cmp: SetCmp,
        ids: Vec<Uuid>,
    },
    StatusCategory {
        negate: bool,
        categories: Vec<String>,
    },
    /// `assignee` / `creator` / `subscriber`: user ids, `@me` kept as is.
    Users {
        field: UserField,
        cmp: SetCmp,
        users: Vec<String>,
    },
    PriorityIn {
        negate: bool,
        values: Vec<i16>,
    },
    /// `lte`: at least as urgent as the value; `gte`: at most (none counts
    /// as the least urgent).
    PriorityBound {
        at_least_as_urgent: bool,
        value: i16,
    },
    Date {
        field: DateField,
        cmp: DateCmp,
    },
    Relation {
        kind: RelationCheck,
        expected: bool,
    },
    TextContains(String),
}

/// Fields compared against id lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdField {
    Project,
    Status,
    Label,
    Parent,
    Team,
}

/// Fields compared against user ids.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserField {
    Assignee,
    Creator,
    Subscriber,
}

/// Set comparators.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetCmp {
    /// Any of the values.
    In,
    /// Every value (labels only).
    All,
    NotIn,
    /// No value at all.
    Empty,
    /// At least one value.
    NotEmpty,
}

/// Date and timestamp fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateField {
    DueDate,
    StartDate,
    CreatedAt,
    UpdatedAt,
    CompletedAt,
}

impl DateField {
    /// SQL expression giving the field as a `date` in the viewer's zone.
    /// `None` = needs the time zone parameter (timestamp columns).
    fn column(self) -> (&'static str, bool) {
        match self {
            Self::DueDate => ("t.due_date", false),
            Self::StartDate => ("t.start_date", false),
            Self::CreatedAt => ("t.created_at", true),
            Self::UpdatedAt => ("t.updated_at", true),
            Self::CompletedAt => ("t.completed_at", true),
        }
    }
}

/// Date comparators with resolved dates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateCmp {
    Before(DateValue),
    After(DateValue),
    On(DateValue),
    Between(DateValue, DateValue),
    Empty,
    NotEmpty,
}

/// A date as written in a filter: fixed, or relative to today.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateValue {
    Fixed(NaiveDate),
    Relative(RelativeDate),
}

/// Relative dates of the filter language.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelativeDate {
    Today,
    Tomorrow,
    EndOfWeek,
    EndOfNextWeek,
    EndOfMonth,
    /// "In the past": today, used with `before`.
    Past,
    Next7Days,
    Last7Days,
    Last30Days,
}

impl RelativeDate {
    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "today" => Self::Today,
            "tomorrow" => Self::Tomorrow,
            "end_of_week" => Self::EndOfWeek,
            "end_of_next_week" => Self::EndOfNextWeek,
            "end_of_month" => Self::EndOfMonth,
            "past" => Self::Past,
            "next_7_days" => Self::Next7Days,
            "last_7_days" => Self::Last7Days,
            "last_30_days" => Self::Last30Days,
            _ => return None,
        })
    }

    /// The date it stands for. Weeks end on Sunday (ISO weeks).
    pub fn resolve(self, today: NaiveDate) -> NaiveDate {
        let days_to_sunday = 6 - i64::from(today.weekday().num_days_from_monday());
        match self {
            Self::Today | Self::Past => today,
            Self::Tomorrow => today + Duration::days(1),
            Self::EndOfWeek => today + Duration::days(days_to_sunday),
            Self::EndOfNextWeek => today + Duration::days(days_to_sunday + 7),
            Self::EndOfMonth => {
                let (year, month) = if today.month() == 12 {
                    (today.year() + 1, 1)
                } else {
                    (today.year(), today.month() + 1)
                };
                NaiveDate::from_ymd_opt(year, month, 1).expect("valid first of month")
                    - Duration::days(1)
            }
            Self::Next7Days => today + Duration::days(7),
            Self::Last7Days => today - Duration::days(7),
            Self::Last30Days => today - Duration::days(30),
        }
    }
}

impl DateValue {
    fn resolve(self, today: NaiveDate) -> NaiveDate {
        match self {
            Self::Fixed(date) => date,
            Self::Relative(relative) => relative.resolve(today),
        }
    }
}

/// Relation checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelationCheck {
    IsBlocked,
    IsBlocking,
    HasDuplicates,
}

// ------------------------------------------------------------------ parsing

fn invalid(pointer: &str, message: impl Into<String>) -> AppError {
    AppError::Validation {
        code: "INVALID_FILTER",
        message: format!("{} (at {})", message.into(), display_pointer(pointer)),
    }
}

fn display_pointer(pointer: &str) -> &str {
    if pointer.is_empty() { "/" } else { pointer }
}

/// Validates a filter. `null` and an empty object mean "no filter" (`None`).
pub fn parse_filter(value: &Value) -> Result<Option<FilterNode>, AppError> {
    match value {
        Value::Null => return Ok(None),
        Value::Object(map) if map.is_empty() => return Ok(None),
        Value::Object(map) => match map.get("v") {
            Some(v) if v == 1 => {}
            _ => return Err(invalid("/v", "Filters must declare \"v\": 1")),
        },
        _ => return Err(invalid("", "A filter is a JSON object")),
    }
    let mut parser = Parser { conditions: 0 };
    parser.node(value, "", 1, true).map(Some)
}

struct Parser {
    conditions: usize,
}

impl Parser {
    fn node(
        &mut self,
        value: &Value,
        pointer: &str,
        depth: usize,
        is_root: bool,
    ) -> Result<FilterNode, AppError> {
        let Some(object) = value.as_object() else {
            return Err(invalid(pointer, "Expected a group or a condition object"));
        };
        if object.contains_key("field") {
            if is_root {
                return Err(invalid(
                    pointer,
                    "The root of a filter is a group with \"op\" and \"conditions\"",
                ));
            }
            self.conditions += 1;
            if self.conditions > MAX_CONDITIONS {
                return Err(invalid(
                    pointer,
                    format!("A filter can have at most {MAX_CONDITIONS} conditions"),
                ));
            }
            return condition(object, pointer).map(FilterNode::Condition);
        }
        if depth > MAX_DEPTH {
            return Err(invalid(
                pointer,
                format!("Filters can nest groups at most {MAX_DEPTH} levels deep"),
            ));
        }
        for key in object.keys() {
            let allowed = ["op", "conditions"].contains(&key.as_str()) || (is_root && key == "v");
            if !allowed {
                return Err(invalid(pointer, format!("Unknown key \"{key}\"")));
            }
        }
        let op = match object.get("op").and_then(Value::as_str) {
            Some("and") => GroupOp::And,
            Some("or") => GroupOp::Or,
            _ => {
                return Err(invalid(
                    &format!("{pointer}/op"),
                    "\"op\" is \"and\" or \"or\"",
                ));
            }
        };
        let Some(items) = object.get("conditions").and_then(Value::as_array) else {
            return Err(invalid(
                &format!("{pointer}/conditions"),
                "\"conditions\" is an array",
            ));
        };
        let conditions = items
            .iter()
            .enumerate()
            .map(|(index, item)| {
                self.node(
                    item,
                    &format!("{pointer}/conditions/{index}"),
                    depth + 1,
                    false,
                )
            })
            .collect::<Result<_, _>>()?;
        Ok(FilterNode::Group { op, conditions })
    }
}

/// Parses one `{ field, cmp, value }` object.
fn condition(
    object: &serde_json::Map<String, Value>,
    pointer: &str,
) -> Result<Condition, AppError> {
    for key in object.keys() {
        if !["field", "cmp", "value"].contains(&key.as_str()) {
            return Err(invalid(pointer, format!("Unknown key \"{key}\"")));
        }
    }
    let field = object.get("field").and_then(Value::as_str).unwrap_or("");
    let cmp = object.get("cmp").and_then(Value::as_str).unwrap_or("");
    let value = object.get("value").unwrap_or(&Value::Null);
    let value_pointer = format!("{pointer}/value");
    let bad_cmp = || {
        invalid(
            &format!("{pointer}/cmp"),
            format!("\"{cmp}\" cannot be used with the field \"{field}\""),
        )
    };

    let id_field = match field {
        "project" => Some(IdField::Project),
        "status" => Some(IdField::Status),
        "label" => Some(IdField::Label),
        "parent" => Some(IdField::Parent),
        "team" => Some(IdField::Team),
        _ => None,
    };
    if let Some(id_field) = id_field {
        let cmp = match (id_field, cmp) {
            (_, "in") => SetCmp::In,
            (IdField::Project | IdField::Status | IdField::Label, "not_in") => SetCmp::NotIn,
            (IdField::Label, "all") => SetCmp::All,
            (IdField::Label | IdField::Parent, "empty") => SetCmp::Empty,
            (IdField::Parent, "not_empty") => SetCmp::NotEmpty,
            _ => return Err(bad_cmp()),
        };
        let ids = if matches!(cmp, SetCmp::Empty | SetCmp::NotEmpty) {
            Vec::new()
        } else {
            string_list(value, &value_pointer)?
                .iter()
                .enumerate()
                .map(|(index, raw)| {
                    Uuid::parse_str(raw)
                        .map_err(|_| invalid(&format!("{value_pointer}/{index}"), "Expected an id"))
                })
                .collect::<Result<_, _>>()?
        };
        return Ok(Condition::Ids {
            field: id_field,
            cmp,
            ids,
        });
    }

    let user_field = match field {
        "assignee" => Some(UserField::Assignee),
        "creator" => Some(UserField::Creator),
        "subscriber" => Some(UserField::Subscriber),
        _ => None,
    };
    if let Some(user_field) = user_field {
        let cmp = match (user_field, cmp) {
            (_, "in") => SetCmp::In,
            (UserField::Assignee | UserField::Creator, "not_in") => SetCmp::NotIn,
            (UserField::Assignee, "empty") => SetCmp::Empty,
            (UserField::Assignee, "not_empty") => SetCmp::NotEmpty,
            _ => return Err(bad_cmp()),
        };
        let users = if matches!(cmp, SetCmp::Empty | SetCmp::NotEmpty) {
            Vec::new()
        } else {
            string_list(value, &value_pointer)?
        };
        return Ok(Condition::Users {
            field: user_field,
            cmp,
            users,
        });
    }

    let date_field = match field {
        "due_date" => Some(DateField::DueDate),
        "start_date" => Some(DateField::StartDate),
        "created_at" => Some(DateField::CreatedAt),
        "updated_at" => Some(DateField::UpdatedAt),
        "completed_at" => Some(DateField::CompletedAt),
        _ => None,
    };
    if let Some(date_field) = date_field {
        let cmp = match cmp {
            "before" => DateCmp::Before(date_value(value, &value_pointer)?),
            "after" => DateCmp::After(date_value(value, &value_pointer)?),
            "on" => DateCmp::On(date_value(value, &value_pointer)?),
            "between" => match value.as_array().map(Vec::as_slice) {
                Some([from, to]) => DateCmp::Between(
                    date_value(from, &format!("{value_pointer}/0"))?,
                    date_value(to, &format!("{value_pointer}/1"))?,
                ),
                _ => return Err(invalid(&value_pointer, "\"between\" takes [from, to]")),
            },
            "empty" => DateCmp::Empty,
            "not_empty" => DateCmp::NotEmpty,
            _ => return Err(bad_cmp()),
        };
        return Ok(Condition::Date {
            field: date_field,
            cmp,
        });
    }

    match field {
        "status_category" => {
            let negate = match cmp {
                "in" => false,
                "not_in" => true,
                _ => return Err(bad_cmp()),
            };
            let categories = string_list(value, &value_pointer)?;
            for (index, category) in categories.iter().enumerate() {
                if super::model::StatusCategory::parse(category).is_none() {
                    return Err(invalid(
                        &format!("{value_pointer}/{index}"),
                        "Status categories are backlog, unstarted, started, completed or canceled",
                    ));
                }
            }
            Ok(Condition::StatusCategory { negate, categories })
        }
        "priority" => match cmp {
            "in" | "not_in" => {
                let Some(items) = value.as_array() else {
                    return Err(invalid(
                        &value_pointer,
                        "Expected a list of priorities 0 to 4",
                    ));
                };
                check_count(items.len(), &value_pointer)?;
                let values = items
                    .iter()
                    .enumerate()
                    .map(|(index, item)| priority(item, &format!("{value_pointer}/{index}")))
                    .collect::<Result<_, _>>()?;
                Ok(Condition::PriorityIn {
                    negate: cmp == "not_in",
                    values,
                })
            }
            "lte" | "gte" => Ok(Condition::PriorityBound {
                at_least_as_urgent: cmp == "lte",
                value: priority(value, &value_pointer)?,
            }),
            _ => Err(bad_cmp()),
        },
        "relation" => {
            let kind = match cmp {
                "is_blocked" => RelationCheck::IsBlocked,
                "is_blocking" => RelationCheck::IsBlocking,
                "has_duplicates" => RelationCheck::HasDuplicates,
                _ => return Err(bad_cmp()),
            };
            let expected = match value {
                Value::Null => true,
                Value::Bool(expected) => *expected,
                _ => return Err(invalid(&value_pointer, "Expected true or false")),
            };
            Ok(Condition::Relation { kind, expected })
        }
        "text" => {
            if cmp != "contains" {
                return Err(bad_cmp());
            }
            match value.as_str().map(str::trim) {
                Some(text) if !text.is_empty() && text.chars().count() <= 200 => {
                    Ok(Condition::TextContains(text.to_string()))
                }
                _ => Err(invalid(
                    &value_pointer,
                    "Expected a text of 1 to 200 characters",
                )),
            }
        }
        _ => Err(invalid(
            &format!("{pointer}/field"),
            format!("Unknown field \"{field}\""),
        )),
    }
}

fn check_count(count: usize, pointer: &str) -> Result<(), AppError> {
    if count == 0 || count > MAX_VALUES {
        return Err(invalid(
            pointer,
            format!("Give between 1 and {MAX_VALUES} values"),
        ));
    }
    Ok(())
}

fn string_list(value: &Value, pointer: &str) -> Result<Vec<String>, AppError> {
    let Some(items) = value.as_array() else {
        return Err(invalid(pointer, "Expected a list"));
    };
    check_count(items.len(), pointer)?;
    items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            item.as_str()
                .map(str::to_string)
                .ok_or_else(|| invalid(&format!("{pointer}/{index}"), "Expected a text value"))
        })
        .collect()
}

fn priority(value: &Value, pointer: &str) -> Result<i16, AppError> {
    value
        .as_i64()
        .filter(|p| (0..=4).contains(p))
        .map(|p| p as i16)
        .ok_or_else(|| invalid(pointer, "Priorities are numbers from 0 to 4"))
}

fn date_value(value: &Value, pointer: &str) -> Result<DateValue, AppError> {
    if let Some(text) = value.as_str() {
        return NaiveDate::parse_from_str(text, "%Y-%m-%d")
            .map(DateValue::Fixed)
            .map_err(|_| invalid(pointer, "Dates are written YYYY-MM-DD"));
    }
    if let Some(name) = value.get("relative").and_then(Value::as_str)
        && let Some(relative) = RelativeDate::parse(name)
    {
        return Ok(DateValue::Relative(relative));
    }
    Err(invalid(
        pointer,
        "Expected a YYYY-MM-DD date or { \"relative\": \"today\" } (today, tomorrow, end_of_week, end_of_next_week, end_of_month, past, next_7_days, last_7_days, last_30_days)",
    ))
}

// ---------------------------------------------------------------- compiling

impl FilterNode {
    /// Appends this filter as one parenthesised SQL predicate.
    pub fn push_sql(&self, builder: &mut QueryBuilder<'_, Postgres>, context: &FilterContext) {
        match self {
            Self::Group { op, conditions } => {
                if conditions.is_empty() {
                    builder.push("TRUE");
                    return;
                }
                let joiner = match op {
                    GroupOp::And => " AND ",
                    GroupOp::Or => " OR ",
                };
                builder.push("(");
                for (index, condition) in conditions.iter().enumerate() {
                    if index > 0 {
                        builder.push(joiner);
                    }
                    condition.push_sql(builder, context);
                }
                builder.push(")");
            }
            Self::Condition(condition) => condition.push_sql(builder, context),
        }
    }
}

/// Replaces `@me` with the viewer's id.
fn resolve_users(users: &[String], context: &FilterContext) -> Vec<String> {
    users
        .iter()
        .map(|user| {
            if user == "@me" {
                context.viewer_id.clone()
            } else {
                user.clone()
            }
        })
        .collect()
}

/// Escapes `%`, `_` and `\` for a LIKE pattern.
fn like_pattern(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len() + 2);
    escaped.push('%');
    for character in text.chars() {
        if matches!(character, '%' | '_' | '\\') {
            escaped.push('\\');
        }
        escaped.push(character);
    }
    escaped.push('%');
    escaped
}

impl Condition {
    fn push_sql(&self, b: &mut QueryBuilder<'_, Postgres>, context: &FilterContext) {
        match self {
            Self::Ids { field, cmp, ids } => push_ids(b, *field, *cmp, ids),
            Self::StatusCategory { negate, categories } => {
                b.push(if *negate { "(NOT (" } else { "((" });
                b.push("t.status_category::text = ANY(");
                b.push_bind(categories.clone());
                b.push(")))");
            }
            Self::Users { field, cmp, users } => {
                let users = resolve_users(users, context);
                match (field, cmp) {
                    (UserField::Assignee, SetCmp::Empty) => b.push(
                        "(NOT EXISTS (SELECT 1 FROM task_assignees a WHERE a.task_id = t.id))",
                    ),
                    (UserField::Assignee, SetCmp::NotEmpty) => {
                        b.push("(EXISTS (SELECT 1 FROM task_assignees a WHERE a.task_id = t.id))")
                    }
                    (UserField::Assignee, _) => {
                        b.push(if *cmp == SetCmp::NotIn {
                            "(NOT EXISTS"
                        } else {
                            "(EXISTS"
                        });
                        b.push(" (SELECT 1 FROM task_assignees a WHERE a.task_id = t.id AND a.user_id = ANY(");
                        b.push_bind(users);
                        b.push(")))")
                    }
                    (UserField::Creator, SetCmp::NotIn) => {
                        b.push("(t.creator_id IS NULL OR NOT (t.creator_id = ANY(");
                        b.push_bind(users);
                        b.push(")))")
                    }
                    (UserField::Creator, _) => {
                        b.push("(t.creator_id = ANY(");
                        b.push_bind(users);
                        b.push("))")
                    }
                    (UserField::Subscriber, _) => {
                        b.push("(EXISTS (SELECT 1 FROM task_subscriptions s WHERE s.task_id = t.id AND NOT s.muted AND s.user_id = ANY(");
                        b.push_bind(users);
                        b.push(")))")
                    }
                };
            }
            Self::PriorityIn { negate, values } => {
                b.push(if *negate { "(NOT (" } else { "((" });
                b.push("t.priority = ANY(");
                b.push_bind(values.clone());
                b.push(")))");
            }
            Self::PriorityBound {
                at_least_as_urgent,
                value,
            } => {
                if *at_least_as_urgent {
                    b.push("(t.priority <> 0 AND t.priority <= ");
                } else {
                    b.push("(t.priority = 0 OR t.priority >= ");
                }
                b.push_bind(*value);
                b.push(")");
            }
            Self::Date { field, cmp } => push_date(b, *field, *cmp, context),
            Self::Relation { kind, expected } => {
                b.push(if *expected {
                    "(EXISTS "
                } else {
                    "(NOT EXISTS "
                });
                b.push(match kind {
                    RelationCheck::IsBlocked => {
                        "(SELECT 1 FROM task_relations r JOIN tasks o ON o.id = r.source_task_id \
                         WHERE r.kind = 'blocks' AND r.target_task_id = t.id AND o.deleted_at IS NULL \
                         AND o.status_category NOT IN ('completed', 'canceled'))"
                    }
                    RelationCheck::IsBlocking => {
                        "(SELECT 1 FROM task_relations r JOIN tasks o ON o.id = r.target_task_id \
                         WHERE r.kind = 'blocks' AND r.source_task_id = t.id AND o.deleted_at IS NULL \
                         AND o.status_category NOT IN ('completed', 'canceled'))"
                    }
                    RelationCheck::HasDuplicates => {
                        "(SELECT 1 FROM task_relations r JOIN tasks o ON o.id = r.source_task_id \
                         WHERE r.kind = 'duplicates' AND r.target_task_id = t.id AND o.deleted_at IS NULL)"
                    }
                });
                b.push(")");
            }
            Self::TextContains(text) => {
                let pattern = like_pattern(text);
                b.push("(t.title ILIKE ");
                b.push_bind(pattern.clone());
                b.push(" OR (p.key || '-' || t.number::text) ILIKE ");
                b.push_bind(pattern);
                b.push(")");
            }
        }
    }
}

fn push_ids(b: &mut QueryBuilder<'_, Postgres>, field: IdField, cmp: SetCmp, ids: &[Uuid]) {
    let ids = ids.to_vec();
    match field {
        IdField::Label => match cmp {
            SetCmp::Empty => {
                b.push("(NOT EXISTS (SELECT 1 FROM task_labels l WHERE l.task_id = t.id))");
            }
            SetCmp::All => {
                let distinct = ids.iter().collect::<std::collections::HashSet<_>>().len() as i64;
                b.push("((SELECT count(DISTINCT l.label_id) FROM task_labels l WHERE l.task_id = t.id AND l.label_id = ANY(");
                b.push_bind(ids);
                b.push(")) = ");
                b.push_bind(distinct);
                b.push(")");
            }
            _ => {
                b.push(if cmp == SetCmp::NotIn {
                    "(NOT EXISTS"
                } else {
                    "(EXISTS"
                });
                b.push(
                    " (SELECT 1 FROM task_labels l WHERE l.task_id = t.id AND l.label_id = ANY(",
                );
                b.push_bind(ids);
                b.push(")))");
            }
        },
        IdField::Parent => match cmp {
            SetCmp::Empty => {
                b.push("(t.parent_task_id IS NULL)");
            }
            SetCmp::NotEmpty => {
                b.push("(t.parent_task_id IS NOT NULL)");
            }
            _ => {
                b.push("(t.parent_task_id = ANY(");
                b.push_bind(ids);
                b.push("))");
            }
        },
        IdField::Project | IdField::Status | IdField::Team => {
            let column = match field {
                IdField::Project => "t.project_id",
                IdField::Status => "t.status_id",
                _ => "p.team_id",
            };
            b.push(if cmp == SetCmp::NotIn { "(NOT (" } else { "((" });
            b.push(column);
            b.push(" = ANY(");
            b.push_bind(ids);
            b.push(")))");
        }
    }
}

fn push_date(
    b: &mut QueryBuilder<'_, Postgres>,
    field: DateField,
    cmp: DateCmp,
    context: &FilterContext,
) {
    let (column, is_timestamp) = field.column();
    let push_column = |b: &mut QueryBuilder<'_, Postgres>| {
        if is_timestamp {
            b.push("(");
            b.push(column);
            b.push(" AT TIME ZONE ");
            b.push_bind(context.time_zone.clone());
            b.push(")::date");
        } else {
            b.push(column);
        }
    };
    let today = context.today;
    b.push("(");
    match cmp {
        DateCmp::Empty | DateCmp::NotEmpty => {
            b.push(column);
            b.push(if cmp == DateCmp::Empty {
                " IS NULL"
            } else {
                " IS NOT NULL"
            });
        }
        DateCmp::Before(value) | DateCmp::After(value) | DateCmp::On(value) => {
            push_column(b);
            b.push(match cmp {
                DateCmp::Before(_) => " < ",
                DateCmp::After(_) => " > ",
                _ => " = ",
            });
            b.push_bind(value.resolve(today));
        }
        DateCmp::Between(from, to) => {
            let (from, to) = (from.resolve(today), to.resolve(today));
            let (from, to) = if from <= to { (from, to) } else { (to, from) };
            push_column(b);
            b.push(" BETWEEN ");
            b.push_bind(from);
            b.push(" AND ");
            b.push_bind(to);
        }
    }
    b.push(")");
}

// ---------------------------------------------------------- display options

/// Groupings accepted by display options (`group_by`, `sub_group_by`).
pub const GROUPINGS: [&str; 8] = [
    "status",
    "status_category",
    "assignee",
    "priority",
    "label",
    "project",
    "parent",
    "none",
];
/// Orders accepted by display options (`order_by`).
pub const ORDERS: [&str; 7] = [
    "manual",
    "priority",
    "due_date",
    "created_desc",
    "updated_desc",
    "title",
    "status",
];
/// Task properties a list or board can show.
pub const PROPERTIES: [&str; 12] = [
    "identifier",
    "priority",
    "status",
    "assignees",
    "labels",
    "due_date",
    "start_date",
    "estimate",
    "project",
    "subtasks",
    "created_at",
    "updated_at",
];

/// Validates display options v1 (`INVALID_DISPLAY`). Missing keys take
/// their defaults in the client; unknown keys are refused so typos surface.
pub fn validate_display(value: &Value) -> Result<(), AppError> {
    let bad = |key: &str, message: &str| AppError::Validation {
        code: "INVALID_DISPLAY",
        message: format!("{message} (at /{key})"),
    };
    let Some(object) = value.as_object() else {
        return Err(bad("", "Display options are a JSON object"));
    };
    if object.get("v").and_then(Value::as_i64) != Some(1) {
        return Err(bad("v", "Display options must declare \"v\": 1"));
    }
    for (key, item) in object {
        let ok = match key.as_str() {
            "v" => true,
            "group_by" | "sub_group_by" => {
                item.is_null() || item.as_str().is_some_and(|g| GROUPINGS.contains(&g))
            }
            "order_by" => item.as_str().is_some_and(|o| ORDERS.contains(&o)),
            "properties" => item.as_array().is_some_and(|list| {
                list.len() <= PROPERTIES.len()
                    && list
                        .iter()
                        .all(|p| p.as_str().is_some_and(|p| PROPERTIES.contains(&p)))
            }),
            "show_subtasks" | "show_empty_groups" => item.is_boolean(),
            "show_completed" => item.as_str().is_some_and(|s| {
                s == "all"
                    || s == "none"
                    || s.strip_prefix("last_")
                        .and_then(|rest| rest.strip_suffix("_days"))
                        .and_then(|days| days.parse::<u16>().ok())
                        .is_some_and(|days| (1..=365).contains(&days))
            }),
            "calendar_date_field" => item
                .as_str()
                .is_some_and(|f| f == "due_date" || f == "start_date"),
            _ => return Err(bad(key, "Unknown display option")),
        };
        if !ok {
            return Err(bad(key, "Invalid value"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn context() -> FilterContext {
        FilterContext {
            viewer_id: "me-1".into(),
            // A Wednesday.
            today: NaiveDate::from_ymd_opt(2026, 12, 9).unwrap(),
            time_zone: "UTC".into(),
        }
    }

    fn compile(filter: Value) -> String {
        let node = parse_filter(&filter).unwrap().unwrap();
        let mut builder = QueryBuilder::new("");
        node.push_sql(&mut builder, &context());
        builder.sql().to_string()
    }

    fn error_of(filter: Value) -> String {
        let error = parse_filter(&filter).unwrap_err();
        assert_eq!(error.code(), "INVALID_FILTER");
        error.public_message()
    }

    fn group(conditions: Value) -> Value {
        json!({ "v": 1, "op": "and", "conditions": conditions })
    }

    #[test]
    fn empty_filters_match_everything() {
        assert_eq!(parse_filter(&Value::Null).unwrap(), None);
        assert_eq!(parse_filter(&json!({})).unwrap(), None);
        assert_eq!(compile(group(json!([]))), "TRUE");
    }

    #[test]
    fn spec_example_compiles_to_bound_sql() {
        let label = Uuid::now_v7();
        let sql = compile(json!({
            "v": 1, "op": "and", "conditions": [
                { "field": "assignee", "cmp": "in", "value": ["@me"] },
                { "field": "priority", "cmp": "in", "value": [1, 2] },
                { "field": "due_date", "cmp": "before", "value": { "relative": "end_of_next_week" } },
                { "op": "or", "conditions": [
                    { "field": "label", "cmp": "in", "value": [label.to_string()] },
                    { "field": "status_category", "cmp": "in", "value": ["started"] }
                ] }
            ]
        }));
        assert_eq!(
            sql,
            "((EXISTS (SELECT 1 FROM task_assignees a WHERE a.task_id = t.id AND a.user_id = ANY($1))) \
             AND ((t.priority = ANY($2))) AND (t.due_date < $3) \
             AND ((EXISTS (SELECT 1 FROM task_labels l WHERE l.task_id = t.id AND l.label_id = ANY($4))) \
             OR ((t.status_category::text = ANY($5)))))"
        );
    }

    #[test]
    fn every_field_compiles() {
        let id = Uuid::now_v7().to_string();
        let cases = [
            (
                json!({"field": "project", "cmp": "not_in", "value": [id]}),
                "(NOT (t.project_id = ANY($1)))",
            ),
            (
                json!({"field": "status", "cmp": "in", "value": [id]}),
                "((t.status_id = ANY($1)))",
            ),
            (
                json!({"field": "team", "cmp": "in", "value": [id]}),
                "((p.team_id = ANY($1)))",
            ),
            (
                json!({"field": "assignee", "cmp": "empty"}),
                "(NOT EXISTS (SELECT 1 FROM task_assignees a WHERE a.task_id = t.id))",
            ),
            (
                json!({"field": "creator", "cmp": "not_in", "value": ["@me"]}),
                "(t.creator_id IS NULL OR NOT (t.creator_id = ANY($1)))",
            ),
            (
                json!({"field": "label", "cmp": "all", "value": [id]}),
                "((SELECT count(DISTINCT l.label_id) FROM task_labels l WHERE l.task_id = t.id AND l.label_id = ANY($1)) = $2)",
            ),
            (
                json!({"field": "label", "cmp": "empty"}),
                "(NOT EXISTS (SELECT 1 FROM task_labels l WHERE l.task_id = t.id))",
            ),
            (
                json!({"field": "priority", "cmp": "lte", "value": 2}),
                "(t.priority <> 0 AND t.priority <= $1)",
            ),
            (
                json!({"field": "priority", "cmp": "gte", "value": 3}),
                "(t.priority = 0 OR t.priority >= $1)",
            ),
            (
                json!({"field": "created_at", "cmp": "between", "value": ["2026-01-01", {"relative": "today"}]}),
                "((t.created_at AT TIME ZONE $1)::date BETWEEN $2 AND $3)",
            ),
            (
                json!({"field": "completed_at", "cmp": "not_empty"}),
                "(t.completed_at IS NOT NULL)",
            ),
            (
                json!({"field": "parent", "cmp": "empty"}),
                "(t.parent_task_id IS NULL)",
            ),
            (
                json!({"field": "relation", "cmp": "is_blocked", "value": true}),
                "(EXISTS (SELECT 1 FROM task_relations r JOIN tasks o ON o.id = r.source_task_id WHERE r.kind = 'blocks' AND r.target_task_id = t.id AND o.deleted_at IS NULL AND o.status_category NOT IN ('completed', 'canceled')))",
            ),
            (
                json!({"field": "subscriber", "cmp": "in", "value": ["@me"]}),
                "(EXISTS (SELECT 1 FROM task_subscriptions s WHERE s.task_id = t.id AND NOT s.muted AND s.user_id = ANY($1)))",
            ),
            (
                json!({"field": "text", "cmp": "contains", "value": "login"}),
                "(t.title ILIKE $1 OR (p.key || '-' || t.number::text) ILIKE $2)",
            ),
        ];
        for (condition, expected) in cases {
            assert_eq!(
                compile(group(json!([condition.clone()]))),
                format!("({expected})"),
                "{condition}"
            );
        }
    }

    #[test]
    fn relative_dates_resolve_against_today() {
        let today = context().today; // Wednesday 2026-12-09
        let day = |d| NaiveDate::from_ymd_opt(2026, 12, d).unwrap();
        assert_eq!(RelativeDate::Tomorrow.resolve(today), day(10));
        assert_eq!(RelativeDate::EndOfWeek.resolve(today), day(13));
        assert_eq!(RelativeDate::EndOfNextWeek.resolve(today), day(20));
        assert_eq!(RelativeDate::EndOfMonth.resolve(today), day(31));
        assert_eq!(RelativeDate::Last7Days.resolve(today), day(2));
        assert_eq!(
            RelativeDate::EndOfMonth.resolve(NaiveDate::from_ymd_opt(2027, 2, 3).unwrap()),
            NaiveDate::from_ymd_opt(2027, 2, 28).unwrap()
        );
    }

    #[test]
    fn me_resolves_to_the_viewer() {
        assert_eq!(
            resolve_users(&["@me".into(), "u2".into()], &context()),
            vec!["me-1", "u2"]
        );
    }

    #[test]
    fn like_patterns_are_escaped() {
        assert_eq!(like_pattern("50%_a\\"), "%50\\%\\_a\\\\%");
    }

    #[test]
    fn invalid_filters_point_at_the_faulty_node() {
        assert!(error_of(json!({"op": "and", "conditions": []})).contains("/v"));
        assert!(
            error_of(group(
                json!([{ "field": "colour", "cmp": "in", "value": ["x"] }])
            ))
            .contains("/conditions/0/field")
        );
        assert!(
            error_of(group(
                json!([{ "field": "priority", "cmp": "in", "value": [7] }])
            ))
            .contains("/conditions/0/value/0")
        );
        assert!(
            error_of(group(
                json!([{ "field": "label", "cmp": "before", "value": [] }])
            ))
            .contains("/conditions/0/cmp")
        );
        assert!(
            error_of(group(
                json!([{ "field": "due_date", "cmp": "on", "value": "12/09/2026" }])
            ))
            .contains("YYYY-MM-DD")
        );
        assert!(
            error_of(group(
                json!([{ "field": "project", "cmp": "in", "value": ["nope"] }])
            ))
            .contains("/conditions/0/value/0")
        );
        assert!(
            error_of(json!({"v": 1, "field": "text", "cmp": "contains", "value": "x"}))
                .contains("root")
        );
    }

    #[test]
    fn limits_are_enforced() {
        // Depth: root (1) > 2 > 3 > 4 is fine, a fifth level is not.
        let mut nested = json!({ "op": "and", "conditions": [] });
        for _ in 0..3 {
            nested = json!({ "op": "and", "conditions": [nested] });
        }
        assert!(parse_filter(&group(json!([nested.clone()]))).is_err());
        assert!(parse_filter(&group(nested["conditions"].clone())).is_ok());

        let many: Vec<Value> = (0..=MAX_CONDITIONS)
            .map(|_| json!({ "field": "parent", "cmp": "empty" }))
            .collect();
        assert!(error_of(group(Value::Array(many))).contains("at most 50"));

        let values: Vec<String> = (0..=MAX_VALUES).map(|i| format!("u{i}")).collect();
        assert!(
            error_of(group(
                json!([{ "field": "assignee", "cmp": "in", "value": values }])
            ))
            .contains("between 1 and 100")
        );
    }

    #[test]
    fn display_options_are_validated() {
        assert!(
            validate_display(&json!({
                "v": 1, "group_by": "status", "sub_group_by": null, "order_by": "manual",
                "properties": ["identifier", "priority"], "show_subtasks": true,
                "show_completed": "last_14_days", "show_empty_groups": false,
                "calendar_date_field": "due_date"
            }))
            .is_ok()
        );
        for bad in [
            json!({}),
            json!({"v": 1, "group_by": "colour"}),
            json!({"v": 1, "show_completed": "last_0_days"}),
            json!({"v": 1, "extra": 1}),
            json!({"v": 1, "properties": ["secret"]}),
        ] {
            assert_eq!(
                validate_display(&bad).unwrap_err().code(),
                "INVALID_DISPLAY",
                "{bad}"
            );
        }
    }
}
