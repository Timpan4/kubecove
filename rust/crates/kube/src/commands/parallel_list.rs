//! Decodes large object lists on several threads, with the result or the error
//! that `serde_json::from_str` gives for the whole body.
//!
//! Splitting never decides what is valid. Every part must decode as whole items,
//! and the first part starts at the list's first item, so each later part starts
//! at an item too. A body that does not split that way gets the serial decode.

use kube::api::ObjectList;
use serde::de::{DeserializeOwned, IgnoredAny};
use std::thread;

/// Smaller bodies decode faster than threads start.
const MIN_PART_BYTES: usize = 512 * 1024;
const MAX_PARTS: usize = 6;

pub(super) fn decode<P>(text: &str) -> serde_json::Result<ObjectList<P>>
where
    P: DeserializeOwned + Clone + Send,
{
    decode_parts(text, part_count(text.len())).map_or_else(|| serde_json::from_str(text), Ok)
}

fn part_count(body_bytes: usize) -> usize {
    let available_threads = thread::available_parallelism().map_or(1, usize::from);

    (body_bytes / MIN_PART_BYTES)
        .min(MAX_PARTS)
        .min(available_threads)
}

/// `None` when the list does not split, or a part does not decode on its own.
fn decode_parts<P>(text: &str, max_parts: usize) -> Option<ObjectList<P>>
where
    P: DeserializeOwned + Clone + Send,
{
    if max_parts < 2 {
        return None;
    }

    let body = ListBody::find(text)?;
    let item_parts = split_between_items(body.items, max_parts)?;
    let mut list = body.decode_without_items()?;

    let decoded_parts = decode_on_threads(&item_parts)?;
    list.items
        .reserve_exact(decoded_parts.iter().map(Vec::len).sum());
    for items in decoded_parts {
        list.items.extend(items);
    }

    Some(list)
}

/// The text of a list, cut inside the brackets of its `items` array.
struct ListBody<'a> {
    before_items: &'a str,
    items: &'a str,
    after_items: &'a str,
}

impl<'a> ListBody<'a> {
    fn find(text: &'a str) -> Option<Self> {
        const ITEMS_OPENING: &str = "\"items\":[";

        let key_start = text.find(ITEMS_OPENING)?;
        // An escaped quote is inside a longer key, such as `"x\"items"`.
        let is_part_of_another_key = text[..key_start].ends_with('\\');
        let (before_items, rest) = text.split_at(key_start + ITEMS_OPENING.len());
        if is_part_of_another_key || !opens_only_the_list(before_items) {
            return None;
        }

        // When a later field holds an array too, this is not the end of the items,
        // and the last part does not decode.
        let (items, after_items) = rest.split_at(rest.rfind(']')?);

        Some(Self {
            before_items,
            items,
            after_items,
        })
    }

    fn decode_without_items<P>(&self) -> Option<ObjectList<P>>
    where
        P: DeserializeOwned + Clone,
    {
        let without_items = [self.before_items, self.after_items].concat();
        serde_json::from_str(&without_items).ok()
    }
}

/// Whether `items` belongs to the list itself and not to an object in it, such
/// as its metadata: only then do these two brackets close everything.
fn opens_only_the_list(before_items: &str) -> bool {
    let closed = format!("{before_items}]}}");
    serde_json::from_str::<IgnoredAny>(&closed).is_ok()
}

/// Cuts `items` at commas between items, into two to `max_parts` parts of similar size.
fn split_between_items(items: &str, max_parts: usize) -> Option<Vec<&str>> {
    const ITEM_END: &str = "}";

    // Items of one list open with the same key: `{"metadata":`. Objects inside an
    // item can open with it too, but a part that is cut there does not decode.
    let (item_opening, _) = items.split_once(':')?;
    let item_boundary = format!("{ITEM_END},{item_opening}:");
    let min_part_bytes = items.len() / max_parts;

    let mut parts = Vec::with_capacity(max_parts);
    let mut remaining = items;
    while parts.len() + 1 < max_parts {
        let search_start = remaining.ceil_char_boundary(min_part_bytes);
        let Some(boundary_offset) = remaining[search_start..].find(&item_boundary) else {
            break;
        };

        let (part, rest) = remaining.split_at(search_start + boundary_offset + ITEM_END.len());
        parts.push(part);
        remaining = rest.strip_prefix(',')?;
    }
    parts.push(remaining);

    (parts.len() >= 2).then_some(parts)
}

/// Decodes the first part on this thread and each other part on its own.
fn decode_on_threads<P>(item_parts: &[&str]) -> Option<Vec<Vec<P>>>
where
    P: DeserializeOwned + Send,
{
    let (first_part, other_parts) = item_parts.split_first()?;

    thread::scope(|scope| {
        let mut workers = Vec::with_capacity(other_parts.len());
        for part in other_parts {
            // `thread::spawn` panics when the system refuses a thread.
            let worker = thread::Builder::new().spawn_scoped(scope, || decode_items(part));
            workers.push(worker.ok()?);
        }

        let mut decoded_parts = Vec::with_capacity(item_parts.len());
        decoded_parts.push(decode_items(first_part)?);
        for worker in workers {
            decoded_parts.push(worker.join().ok().flatten()?);
        }

        Some(decoded_parts)
    })
}

/// The list takes two levels of `serde_json`'s nesting limit, so a part is read
/// inside two arrays to accept exactly the items the serial decode accepts.
fn decode_items<P: DeserializeOwned>(part: &str) -> Option<Vec<P>> {
    let nested = format!("[[{part}]]");
    let (items,) = serde_json::from_str::<(Vec<P>,)>(&nested).ok()?;

    Some(items)
}

#[cfg(test)]
#[path = "parallel_list_tests.rs"]
mod tests;
