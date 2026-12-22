//! Every case compares with the serial decode, for each possible part count.

use super::*;
use kube::api::DynamicObject;
use serde_json::{Value, json};

const MAX_PARTS: usize = 24;

fn serial(text: &str) -> serde_json::Result<ObjectList<DynamicObject>> {
    serde_json::from_str(text)
}

/// Whether some part count split the list. Each split must equal the serial decode.
fn splits(text: &str) -> bool {
    let expected = serial(text).map(|list| serde_json::to_string(&list).unwrap());
    let mut any_split = false;

    for part_count in 2..=MAX_PARTS {
        if let Some(list) = decode_parts::<DynamicObject>(text, part_count) {
            assert_eq!(
                &serde_json::to_string(&list).unwrap(),
                expected.as_ref().unwrap()
            );
            any_split = true;
        }
    }

    any_split
}

fn item(index: usize) -> Value {
    json!({
        "metadata": {
            "name": format!("item-{index}"),
            // Text that looks like a boundary, a list and a closing bracket.
            "annotations": {"note": "},{\"metadata\":{}}],\"items\":[ å\\"}
        },
        "spec": {"containers": [{"name": "app"}, {"name": "sidecar"}]}
    })
}

fn list(items: &[Value]) -> Value {
    json!({
        "kind": "PodList",
        "apiVersion": "v1",
        "metadata": {"resourceVersion": "42", "continue": "next"},
        "items": items
    })
}

#[test]
fn split_lists_keep_every_item_in_order_with_their_metadata() {
    let items: Vec<_> = (0..40).map(item).collect();
    assert!(splits(&list(&items).to_string()));
    assert!(splits(&list(&items[..2]).to_string()));
}

#[test]
fn fields_after_the_items_are_kept() {
    let items: Vec<_> = (0..12).map(item).collect();
    let items = serde_json::to_string(&items).unwrap();
    let text = format!(
        r#"{{"items":{items},"kind":"PodList","apiVersion":"v1","metadata":{{"resourceVersion":"7"}}}}"#
    );

    assert!(splits(&text));
}

#[test]
fn nested_objects_that_look_like_items_are_not_split_into_items() {
    let items: Vec<_> = (0..12)
        .map(|index| {
            let templates: Vec<_> = (0..8)
                .map(|template| json!({"metadata": {"name": template.to_string()}}))
                .collect();

            json!({"metadata": {"name": index.to_string()}, "spec": {"templates": templates}})
        })
        .collect();

    splits(&list(&items).to_string());
}

#[test]
fn an_items_field_inside_metadata_is_not_the_list() {
    let items: Vec<_> = (0..12).map(item).collect();
    let nested = serde_json::to_string(&items).unwrap();
    let text = format!(
        r#"{{"kind":"PodList","apiVersion":"v1","metadata":{{"items":{nested}}},"items":{nested}}}"#
    );

    assert!(!splits(&text));
}

#[test]
fn a_key_that_ends_like_the_items_key_is_not_the_list() {
    let items: Vec<_> = (0..12).map(item).collect();
    let nested = Value::Array(items);
    let text = format!(r#"{{"kind":"PodList","apiVersion":"v1","items" :[],"x\"items":{nested}}}"#);

    assert_eq!(serial(&text).unwrap().items, []);
    assert!(!splits(&text));
}

#[test]
fn unusual_but_valid_lists_match_the_serial_decode() {
    let items: Vec<_> = (0..12).map(item).collect();

    splits(&serde_json::to_string_pretty(&list(&items)).unwrap());
    splits(&list(&items).to_string().replace("}},{", "}} , {"));
    assert!(!splits(&list(&[]).to_string()));
    assert!(!splits(&list(&items[..1]).to_string()));
    assert!(!splits(
        r#"{"kind":"PodList","apiVersion":"v1","items":null}"#
    ));
}

#[test]
fn a_body_the_serial_decode_rejects_never_decodes() {
    let items: Vec<_> = (0..6).map(item).collect();
    let text = list(&items).to_string();

    for end in (0..text.len()).filter(|&end| text.is_char_boundary(end)) {
        assert!(serial(&text[..end]).is_err());
        assert!(!splits(&text[..end]), "truncated at {end}");
    }

    let broken = [
        text.replace("]}}],\"kind\"", "]}},],\"kind\""),
        text.replace("\"item-3\"", "3"),
        text.replace("\"item-3\"", "\"item-3"),
        text.replace("}},{\"metadata\"", "}}{\"metadata\""),
        format!("{text}{{}}"),
        format!("{text}]"),
        text.replacen("\"items\":[", "\"items\":[],\"items\":[", 1),
    ];

    for text in broken {
        let Err(expected) = serial(&text) else {
            // Valid after all, so any split has to equal the serial decode.
            splits(&text);
            continue;
        };

        assert!(!splits(&text), "{text}");
        let error = decode::<DynamicObject>(&text).err().unwrap();
        assert_eq!(error.to_string(), expected.to_string());
    }
}

/// `serde_json` stops at 128 levels, and the list itself takes two of them.
#[test]
fn an_item_nested_to_the_limit_decodes_only_when_the_serial_decode_accepts_it() {
    for depth in 120..130 {
        let mut items: Vec<_> = (0..6).map(item).collect();
        items[3]["status"] = (0..depth).fold(Value::Null, |inner, _| json!([inner]));

        let text = list(&items).to_string();
        assert_eq!(splits(&text), serial(&text).is_ok(), "depth {depth}");
    }
}
