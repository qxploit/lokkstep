//! Manual ordering with fractional index keys.
//!
//! Projects, tasks inside a project, saved views and pins keep a manual order
//! in a `sort_order TEXT COLLATE "C"` column. Each key is a base-62 fraction
//! (`0-9A-Za-z`, compared byte by byte); to place an item between two others
//! we compute a key strictly between their keys, so a move rewrites one row
//! instead of renumbering the list. Keys never end with `0`, which keeps room
//! to insert before any key.
//!
//! Keys grow when users keep inserting at the same spot. When a key gets
//! longer than [`REBALANCE_THRESHOLD`] the caller rewrites the whole list
//! with [`evenly_spaced_keys`].

/// Base-62 digits in byte order, so string order equals numeric order.
const DIGITS: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

/// Keys longer than this trigger a rebalance of the list they belong to.
pub const REBALANCE_THRESHOLD: usize = 64;

fn digit_value(byte: u8) -> usize {
    DIGITS
        .iter()
        .position(|d| *d == byte)
        .expect("sort keys only contain base-62 digits")
}

/// A key strictly between `before` and `after`. `None` means the start or
/// the end of the list. Panics if `before >= after` or a key is not a valid
/// sort key: callers pass keys read from the database in sorted order.
pub fn key_between(before: Option<&str>, after: Option<&str>) -> String {
    match (before, after) {
        // Prepending: step the first key down (see `key_before`).
        (None, Some(after)) => key_before(after.as_bytes()),
        _ => {
            let before = before.unwrap_or("");
            if let Some(after) = after {
                assert!(
                    before < after,
                    "sort keys out of order: {before:?} >= {after:?}"
                );
            }
            midpoint(before.as_bytes(), after.map(str::as_bytes))
        }
    }
}

/// A key just below the first key `b`: its first digit minus one, so a list that grows
/// at the front gains one character every 61 items instead of every few.
fn key_before(b: &[u8]) -> String {
    match digit_value(b[0]) {
        0 => "0".to_string() + &key_before(&b[1..]),
        // "1" is preceded by "0z", "0y"... (the largest next level).
        1 => "0z".to_string(),
        digit => (DIGITS[digit - 1] as char).to_string(),
    }
}

/// Midpoint of two base-62 fractions `0.a` and `0.b` (b = 1 when `None`).
fn midpoint(a: &[u8], b: Option<&[u8]>) -> String {
    if let Some(b) = b {
        // Shared prefix: keep it and recurse on what differs. A missing digit
        // in `a` counts as '0'.
        let common = (0..b.len())
            .take_while(|&i| a.get(i).copied().unwrap_or(b'0') == b[i])
            .count();
        if common > 0 {
            let prefix = String::from_utf8(b[..common].to_vec()).expect("ASCII");
            let a_rest = if a.len() > common { &a[common..] } else { &[] };
            return prefix + &midpoint(a_rest, Some(&b[common..]));
        }
    }
    let digit_a = a.first().map_or(0, |d| digit_value(*d));
    let digit_b = b.map_or(DIGITS.len(), |b| digit_value(b[0]));
    // Appending after `a`: step its first digit up instead of halving the
    // gap, so a list that only grows at the end gains one character every
    // 61 items, not every few.
    if b.is_none() && !a.is_empty() {
        return if digit_a + 1 < DIGITS.len() {
            (DIGITS[digit_a + 1] as char).to_string()
        } else if a.len() == 1 {
            // "z" is followed by "z1", "z2"... (the smallest next level).
            "z1".to_string()
        } else {
            (DIGITS[digit_a] as char).to_string() + &midpoint(&a[1..], None)
        };
    }
    if digit_b - digit_a > 1 {
        let middle = (digit_a + digit_b).div_ceil(2);
        return (DIGITS[middle] as char).to_string();
    }
    // Adjacent digits: keep `a`'s first digit and go one level deeper.
    match b {
        Some(b) if b.len() > 1 => (b[0] as char).to_string(),
        _ => {
            let rest = if a.len() > 1 { &a[1..] } else { &[] };
            (DIGITS[digit_a] as char).to_string() + &midpoint(rest, None)
        }
    }
}

/// True when the list holding `key` should be rebalanced.
pub fn needs_rebalance(key: &str) -> bool {
    key.len() > REBALANCE_THRESHOLD
}

/// `count` short keys in increasing order, for rewriting a whole list.
/// Every key has the same width followed by `V` (the middle digit), so none
/// ends with `0` and each leaves room on both sides.
pub fn evenly_spaced_keys(count: usize) -> Vec<String> {
    let mut width = 1;
    while DIGITS.len().pow(width as u32) <= count {
        width += 1;
    }
    (1..=count)
        .map(|position| {
            let mut digits = vec![b'0'; width];
            let mut value = position;
            for slot in digits.iter_mut().rev() {
                *slot = DIGITS[value % DIGITS.len()];
                value /= DIGITS.len();
            }
            let mut key = String::from_utf8(digits).expect("ASCII");
            key.push('V');
            key
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_between(before: Option<&str>, after: Option<&str>) -> String {
        let key = key_between(before, after);
        if let Some(before) = before {
            assert!(before < key.as_str(), "{before:?} < {key:?}");
        }
        if let Some(after) = after {
            assert!(key.as_str() < after, "{key:?} < {after:?}");
        }
        assert!(!key.ends_with('0'), "{key:?} ends with 0");
        key
    }

    #[test]
    fn first_key_and_neighbours() {
        assert_eq!(key_between(None, None), "V");
        assert_eq!(key_between(Some("V"), None), "W");
        assert_eq!(key_between(None, Some("V")), "U");
        assert_between(Some("V"), None);
        assert_between(None, Some("V"));
        assert_between(Some("A"), Some("B"));
        assert_between(Some("A"), Some("A1"));
        assert_between(Some("Az"), Some("B"));
    }

    #[test]
    fn appending_and_prepending_many_times_stays_ordered() {
        let mut keys = vec![key_between(None, None)];
        for _ in 0..500 {
            let last = keys.last().unwrap().clone();
            keys.push(assert_between(Some(&last), None));
        }
        for _ in 0..500 {
            let first = keys[0].clone();
            keys.insert(0, assert_between(None, Some(&first)));
        }
        let mut sorted = keys.clone();
        sorted.sort();
        assert_eq!(keys, sorted);
        assert!(
            keys.iter().all(|k| k.len() <= 16),
            "keys stay short at the ends"
        );
    }

    #[test]
    fn repeated_inserts_at_one_spot_eventually_need_a_rebalance() {
        let low = key_between(None, None);
        let mut high = key_between(Some(&low), None);
        let mut rebalance_seen = false;
        for _ in 0..1000 {
            high = assert_between(Some(&low), Some(&high));
            if needs_rebalance(&high) {
                rebalance_seen = true;
                break;
            }
        }
        assert!(rebalance_seen);
    }

    #[test]
    fn evenly_spaced_keys_are_sorted_and_leave_room() {
        for count in [0, 1, 61, 62, 4000] {
            let keys = evenly_spaced_keys(count);
            assert_eq!(keys.len(), count);
            assert!(keys.windows(2).all(|w| w[0] < w[1]));
            if let Some(first) = keys.first() {
                assert_between(None, Some(first));
                assert_between(Some(keys.last().unwrap()), None);
            }
        }
    }
}
