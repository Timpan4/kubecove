//! Lookups in the untyped objects a list reads, cheap enough to run many times per row.
use serde_json::Value;

/// The value at `path`, such as `/status/conditions`. [`Value::pointer`] allocates for every key to
/// resolve `~` escapes, which a `path` here must not use.
pub(crate) fn at<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    debug_assert!(!path.contains('~'), "{path} needs Value::pointer");
    if path.is_empty() {
        return Some(value);
    }
    path.strip_prefix('/')?
        .split('/')
        .try_fold(value, |value, key| match value {
            Value::Object(fields) => fields.get(key),
            Value::Array(items) => items.get(key.parse::<usize>().ok()?),
            _ => None,
        })
}

#[cfg(test)]
mod tests {
    use super::at;
    use serde_json::json;

    #[test]
    fn finds_what_a_json_pointer_finds() {
        let value = json!({"a": {"b": [1, {"c": null}], "": 2}, "d": "text"});
        for path in [
            "", "/", "/a", "/a/", "/a/b", "/a/b/1/c", "/a/b/2", "/a/b/x", "/d/e", "/x", "a",
        ] {
            assert_eq!(at(&value, path), value.pointer(path), "{path}");
        }
    }
}
