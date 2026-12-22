//! Decodes large object lists on several threads. The result, including the
//! error of a body that does not decode, is that of `serde_json::from_str`.
//!
//! Failure modes:
//! 1. A split lands inside a string or a nested array, so an item is cut,
//!    dropped or read twice.
//! 2. Items come back in another order.
//! 3. `items` is matched inside metadata, or occurs twice.
//! 4. List metadata, or fields after `items`, are lost.
//! 5. A malformed item, a truncated body or trailing text decodes, or reports
//!    another error than the serial decode.
//! 6. Whitespace, an empty list, `null` items or a single item breaks it.
//! 7. An item passes `serde_json`'s nesting limit on its own but not in the list.
//! 8. The system refuses a thread.
//!
//! Each part must hold only whole items, up to the comma before the next part.
//! The first part starts at the list's own first item, so every later start is
//! an item's start too. Anything else gives up, and the caller decodes the
//! whole body as before.

use kube::api::ObjectList;
use serde::de::{DeserializeOwned, IgnoredAny};

/// Smaller bodies decode faster than threads start.
const MIN_PART_BYTES: usize = 512 * 1024;
const MAX_PARTS: usize = 6;

pub(super) fn decode<P>(text: &str) -> serde_json::Result<ObjectList<P>>
where
    P: DeserializeOwned + Clone + Send,
{
    let cpus = std::thread::available_parallelism().map_or(1, usize::from);
    let parts = (text.len() / MIN_PART_BYTES).min(MAX_PARTS).min(cpus);
    match decode_parts(text, parts) {
        Some(list) => Ok(list),
        None => serde_json::from_str(text),
    }
}

/// Reads a part that holds exactly the objects of one list, separated by commas.
/// It is read inside two arrays, for the two levels the list itself takes of
/// `serde_json`'s nesting limit.
fn read_items<P: DeserializeOwned>(part: &str) -> Option<Vec<P>> {
    let nested = format!("[[{part}]]");
    let (items,) = serde_json::from_str::<(Vec<P>,)>(&nested).ok()?;
    Some(items)
}

/// `None` when the list is not split, or a part does not decode on its own.
fn decode_parts<P>(text: &str, parts: usize) -> Option<ObjectList<P>>
where
    P: DeserializeOwned + Clone + Send,
{
    const ITEMS: &str = "\"items\":[";
    if parts < 2 {
        return None;
    }
    let start = text.find(ITEMS)? + ITEMS.len();
    let (head, body) = text.split_at(start);
    // The brackets close only when `items` belongs to the list itself.
    serde_json::from_str::<IgnoredAny>(&format!("{head}]}}")).ok()?;

    // Items of one list start with the same key: `{"metadata":`.
    let first_key = body.get(..body.find(':')? + 1)?;
    let boundary = format!("}},{first_key}");
    let mut starts = vec![0];
    for part in 1..parts {
        let target = (body.len() / parts * part).max(*starts.last()?);
        let from = (target..body.len()).find(|&at| body.is_char_boundary(at))?;
        let Some(found) = body[from..].find(&boundary) else {
            break;
        };
        starts.push(from + found + "},".len());
    }
    if starts.len() < 2 {
        return None;
    }

    // The last `]` closes the list, unless later fields hold another one. Then
    // the last part does not decode.
    let end = body.rfind(']')?;
    let read = |index: usize| {
        let end = starts.get(index + 1).map_or(end, |next| next - 1);
        read_items::<P>(body.get(starts[index]..end)?)
    };
    let read = &read;
    let decoded = std::thread::scope(|scope| {
        let mut others = Vec::with_capacity(starts.len() - 1);
        for index in 1..starts.len() {
            // Without a thread the caller decodes the body itself.
            let part = std::thread::Builder::new().spawn_scoped(scope, move || read(index));
            others.push(part.ok()?);
        }
        let mut decoded = vec![read(0)?];
        for part in others {
            decoded.push(part.join().ok().flatten()?);
        }
        Some(decoded)
    })?;
    let mut list: ObjectList<P> = serde_json::from_str(&format!("{head}{}", &body[end..])).ok()?;
    list.items.reserve_exact(decoded.iter().map(Vec::len).sum());
    for items in decoded {
        list.items.extend(items);
    }
    Some(list)
}

#[cfg(test)]
#[path = "parallel_list_tests.rs"]
mod tests;
