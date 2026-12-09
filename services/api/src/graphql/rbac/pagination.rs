//! Relay-style connections with keyset cursors (README conventions):
//! `first` defaults to 50 and is at most 100; a cursor is base64url of a
//! JSON array `[list tag, sort key values..., row id]`. The tag makes a
//! cursor from another list (or another sort order) fail with
//! INVALID_CURSOR instead of silently returning a wrong page.

use async_graphql::{
    OutputType,
    connection::{Connection, Edge},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::{AppError, rbac::errors};

pub const DEFAULT_PAGE_SIZE: i64 = 50;
pub const MAX_PAGE_SIZE: i64 = 100;

/// Validated page size.
pub fn page_size(first: Option<i32>) -> Result<i64, AppError> {
    match first {
        None => Ok(DEFAULT_PAGE_SIZE),
        Some(first) if (1..=MAX_PAGE_SIZE as i32).contains(&first) => Ok(first as i64),
        Some(_) => Err(AppError::BadRequest(format!(
            "`first` must be between 1 and {MAX_PAGE_SIZE}."
        ))),
    }
}

/// Encodes the sort key of a row for the list `tag`.
pub fn encode_cursor(tag: &str, key: Value) -> String {
    let payload = serde_json::json!([tag, key]);
    URL_SAFE_NO_PAD.encode(payload.to_string())
}

/// Decodes a cursor of the list `tag` into its sort key.
pub fn decode_cursor<T: DeserializeOwned>(
    tag: &str,
    cursor: Option<&str>,
) -> Result<Option<T>, AppError> {
    let Some(cursor) = cursor else {
        return Ok(None);
    };
    let bytes = URL_SAFE_NO_PAD
        .decode(cursor)
        .map_err(|_| errors::invalid_cursor())?;
    let (cursor_tag, key): (String, T) =
        serde_json::from_slice(&bytes).map_err(|_| errors::invalid_cursor())?;
    if cursor_tag != tag {
        return Err(errors::invalid_cursor());
    }
    Ok(Some(key))
}

/// Builds a connection from `limit + 1` fetched rows: the extra row only
/// tells that a next page exists.
pub fn connection<Row, Node: OutputType>(
    mut rows: Vec<Row>,
    limit: i64,
    has_previous_page: bool,
    tag: &str,
    key_of: impl Fn(&Row) -> Value,
    node_of: impl Fn(Row) -> Node,
) -> Connection<String, Node> {
    let has_next_page = rows.len() as i64 > limit;
    rows.truncate(limit as usize);
    let mut connection = Connection::new(has_previous_page, has_next_page);
    connection.edges.extend(rows.into_iter().map(|row| {
        let cursor = encode_cursor(tag, key_of(&row));
        Edge::new(cursor, node_of(row))
    }));
    connection
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn cursors_round_trip_and_are_bound_to_their_list() {
        let id = Uuid::now_v7();
        let cursor = encode_cursor("groups", serde_json::json!(["design", id]));
        let key: Option<(String, Uuid)> = decode_cursor("groups", Some(&cursor)).unwrap();
        assert_eq!(key, Some(("design".to_string(), id)));
        let wrong: Result<Option<(String, Uuid)>, _> = decode_cursor("positions", Some(&cursor));
        assert_eq!(wrong.unwrap_err().code(), "INVALID_CURSOR");
        let garbage: Result<Option<Uuid>, _> = decode_cursor("groups", Some("not a cursor"));
        assert_eq!(garbage.unwrap_err().code(), "INVALID_CURSOR");
    }

    #[test]
    fn page_sizes_are_bounded() {
        assert_eq!(page_size(None).unwrap(), 50);
        assert_eq!(page_size(Some(100)).unwrap(), 100);
        assert!(page_size(Some(0)).is_err());
        assert!(page_size(Some(101)).is_err());
    }
}
