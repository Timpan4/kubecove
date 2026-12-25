//! Where a chart's schema refuses the values: the line and the path of each `at '/a/b': reason`.

use tree_sitter::{Node, Parser};

/// One line for each problem, or the whole message when it names no place.
pub(super) fn problems(message: &str, values_yaml: &str) -> String {
    let found: Vec<String> = message
        .lines()
        .flat_map(|line| line.split_once("at '"))
        .filter_map(|(_, rest)| rest.split_once("': "))
        .map(|(pointer, reason)| problem(pointer, reason, values_yaml))
        .collect();
    if found.is_empty() {
        format!("values: {message}")
    } else {
        found.join("\n")
    }
}

fn problem(pointer: &str, reason: &str, values_yaml: &str) -> String {
    let segments: Vec<String> = pointer
        .split('/')
        .skip(1)
        .map(|segment| segment.replace("~1", "/").replace("~0", "~"))
        .collect();
    if segments.is_empty() {
        return format!("values: {reason}");
    }
    let path = segments.join(".");
    match line_of(&segments, values_yaml) {
        Some(line) => format!("Line {line}, {path}: {reason}"),
        None => format!(
            "{path}: {reason}. It is not in this document, so it comes from the current values or the chart."
        ),
    }
}

/// The line, from 1, where the value at this path starts.
fn line_of(segments: &[String], text: &str) -> Option<usize> {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_yaml::LANGUAGE.into())
        .ok()?;
    let tree = parser.parse(text, None)?;
    let mut value = Some(tree.root_node());
    let mut line = None;
    for segment in segments {
        let holder = collection(value?)?;
        let mut cursor = holder.walk();
        let mut children = holder.named_children(&mut cursor);
        let place;
        if holder.kind().ends_with("mapping") {
            place = children.find(|pair| {
                pair.child_by_field_name("key").is_some_and(|key| {
                    let key = &text[key.byte_range()];
                    key.trim_matches(['"', '\'']) == segment
                })
            })?;
            value = place.child_by_field_name("value");
        } else {
            let index = segment.parse().ok()?;
            place = children
                .filter(|child| child.kind() != "comment")
                .nth(index)?;
            value = Some(place);
        }
        line = Some(place.start_position().row + 1);
    }
    line
}

/// The mapping or sequence inside a document, a node or a sequence item.
fn collection(node: Node<'_>) -> Option<Node<'_>> {
    match node.kind() {
        "block_mapping" | "flow_mapping" | "block_sequence" | "flow_sequence" => Some(node),
        "stream" | "document" | "block_node" | "flow_node" | "block_sequence_item" => {
            let mut cursor = node.walk();
            let children: Vec<_> = node.named_children(&mut cursor).collect();
            children.into_iter().find_map(collection)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::problems;

    #[test]
    fn a_problem_names_the_line_of_its_value() {
        let values = "# note\nimage:\n  \"tag\": 5\nports:\n  - 80\n  - {name: 7}\n";
        for (pointer, expected) in [
            ("/image/tag", "Line 3, image.tag: bad"),
            ("/ports/1", "Line 6, ports.1: bad"),
            ("/ports/1/name", "Line 6, ports.1.name: bad"),
        ] {
            assert_eq!(problems(&format!("at '{pointer}': bad"), values), expected);
        }
    }

    #[test]
    fn a_value_from_elsewhere_gets_no_line() {
        let shown = problems("- at '/image/tag': bad\n- at '': worse", "image: {}\n");
        let (tag, root) = shown.split_once('\n').unwrap();
        assert!(tag.starts_with("image.tag: bad. It is not in this document"));
        assert_eq!(root, "values: worse");
        assert_eq!(problems("Not readable", ""), "values: Not readable");
    }
}
