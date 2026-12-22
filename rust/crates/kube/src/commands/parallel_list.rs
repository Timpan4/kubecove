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
//!
//! Each part must end exactly where the next one starts. The first part starts
//! at the list's own first item, so every later start is an item's start too.
//! Anything else gives up, and the caller decodes the whole body as before.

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

/// Reads objects separated by commas from the start of `text`. Returns them
/// with the offset after the last one.
fn read_items<P: DeserializeOwned>(text: &str) -> Option<(Vec<P>, usize)> {
    let mut items = Vec::new();
    let mut offset = 0;
    loop {
        let mut item = serde_json::Deserializer::from_str(&text[offset..]).into_iter::<P>();
        items.push(item.next()?.ok()?);
        offset += item.byte_offset();
        if text.as_bytes().get(offset) != Some(&b',') {
            return Some((items, offset));
        }
        offset += 1;
        if offset == text.len() {
            return Some((items, offset));
        }
    }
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

    let read = |index: usize| {
        let end = starts.get(index + 1).copied().unwrap_or(body.len());
        let (items, read) = read_items::<P>(&body[starts[index]..end])?;
        let last = index + 1 == starts.len();
        // A part ends at the next one's start, the last at the closing bracket.
        let complete = if last {
            body.as_bytes().get(starts[index] + read) == Some(&b']')
        } else {
            starts[index] + read == end
        };
        complete.then_some((items, starts[index] + read))
    };
    let read = &read;
    let decoded: Vec<_> = std::thread::scope(|scope| {
        let others: Vec<_> = (1..starts.len())
            .map(|index| scope.spawn(move || read(index)))
            .collect();
        let first = read(0);
        std::iter::once(first)
            .chain(others.into_iter().map(|part| part.join().ok().flatten()))
            .collect()
    });
    let decoded = decoded.into_iter().collect::<Option<Vec<_>>>()?;
    let end = decoded.last()?.1;
    let mut list: ObjectList<P> = serde_json::from_str(&format!("{head}{}", &body[end..])).ok()?;
    list.items
        .reserve_exact(decoded.iter().map(|(items, _)| items.len()).sum());
    for (items, _) in decoded {
        list.items.extend(items);
    }
    Some(list)
}

#[cfg(test)]
#[path = "parallel_list_tests.rs"]
mod tests;
