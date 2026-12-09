//! Opaque keyset cursors for Relay connections.
//!
//! A cursor is the base64url (no padding) of a JSON array
//! `[order, sort key, row id]`: the name of the sort order it was made for,
//! the row's sort key as text (exactly as Postgres printed it, so it casts
//! back without loss) and the row id as the tie-breaker. Pages are read with
//! `WHERE (key, id) > (cursor key, cursor id)`, never with `OFFSET`, so a
//! page stays correct while rows are inserted elsewhere.
//!
//! A cursor made for another order (or garbage) is refused with
//! `INVALID_CURSOR`.

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use uuid::Uuid;

use crate::AppError;

/// Default page size of every connection.
pub const DEFAULT_PAGE_SIZE: usize = 50;
/// Largest page a client may ask for.
pub const MAX_PAGE_SIZE: usize = 100;

/// A decoded cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cursor {
    /// Sort key of the row, as text; `None` when the order has no key
    /// beyond the id.
    pub key: Option<String>,
    pub id: Uuid,
}

/// Encodes the position of a row for the given order.
pub fn encode(order: &str, key: Option<&str>, id: Uuid) -> String {
    let json = serde_json::json!([order, key, id.to_string()]);
    URL_SAFE_NO_PAD.encode(json.to_string())
}

/// Decodes a cursor and checks it was made for `order`.
pub fn decode(order: &str, cursor: &str) -> Result<Cursor, AppError> {
    let invalid = || AppError::Validation {
        code: "INVALID_CURSOR",
        message: "This page cursor is not valid for this list; reload the list from the start."
            .into(),
    };
    let bytes = URL_SAFE_NO_PAD.decode(cursor).map_err(|_| invalid())?;
    let parts: (String, Option<String>, String) =
        serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    if parts.0 != order {
        return Err(invalid());
    }
    let id = Uuid::parse_str(&parts.2).map_err(|_| invalid())?;
    Ok(Cursor { key: parts.1, id })
}

/// Clamps a requested page size (`first` / `last`) to 1..=100, default 50.
pub fn page_size(requested: Option<i32>) -> Result<usize, AppError> {
    match requested {
        None => Ok(DEFAULT_PAGE_SIZE),
        Some(n) if n < 0 => Err(AppError::BadRequest(
            "Page sizes cannot be negative.".into(),
        )),
        Some(n) => Ok((n as usize).clamp(1, MAX_PAGE_SIZE)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursors_round_trip() {
        let id = Uuid::now_v7();
        let cursor = encode("PRIORITY", Some("2"), id);
        assert_eq!(
            decode("PRIORITY", &cursor).unwrap(),
            Cursor {
                key: Some("2".into()),
                id
            }
        );
        let no_key = encode("comments", None, id);
        assert_eq!(decode("comments", &no_key).unwrap().key, None);
    }

    #[test]
    fn cursors_from_another_order_or_garbage_are_refused() {
        let cursor = encode("PRIORITY", Some("2"), Uuid::now_v7());
        assert_eq!(
            decode("TITLE", &cursor).unwrap_err().code(),
            "INVALID_CURSOR"
        );
        for garbage in [
            "",
            "!!",
            "W10",
            &URL_SAFE_NO_PAD.encode("[\"a\",null,\"x\"]"),
        ] {
            assert_eq!(
                decode("a", garbage).unwrap_err().code(),
                "INVALID_CURSOR",
                "{garbage:?}"
            );
        }
    }

    #[test]
    fn page_sizes_are_clamped() {
        assert_eq!(page_size(None).unwrap(), 50);
        assert_eq!(page_size(Some(0)).unwrap(), 1);
        assert_eq!(page_size(Some(500)).unwrap(), 100);
        assert!(page_size(Some(-1)).is_err());
    }
}
