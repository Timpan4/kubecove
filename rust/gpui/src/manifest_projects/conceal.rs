//! Which text of a local file may show without being asked for. The files are the user's own, but
//! a screen is often shared, so likely secret values stay hidden until the user wants to edit them.

use gpui_kit::SharedString;
use kubecove_lib::models::{ManifestFieldChange, ManifestFileRole, is_sensitive_name};
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

const HIDDEN: &str = "(hidden)";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Lines {
    Shown {
        lines: Arc<[SharedString]>,
        /// Values were replaced by `(hidden)`.
        hidden: bool,
    },
    Withheld,
}

/// Text as rows of a windowed list.
pub(super) fn split(text: &str) -> Arc<[SharedString]> {
    text.lines()
        .map(|line| SharedString::from(line.replace('\t', "    ")))
        .collect()
}

/// The lines of a local file without the values that are likely secret. Files that `KubeCove`
/// cannot check line by line are withheld, because a missed value would show on the screen.
pub(super) fn conceal(path: &str, content: &str, role: Option<ManifestFileRole>) -> Lines {
    let name = path.rsplit('/').next().unwrap_or(path);
    let role = role.or_else(|| guess_role(name));
    let extension = name.rsplit_once('.').map(|(_, extension)| extension);
    let yaml = matches!(extension, Some("yaml" | "yml" | "tpl")) || name == "Kustomization";
    if !yaml && extension != Some("json") {
        return Lines::Withheld;
    }
    let secret = declares_secret(content);
    if secret && (!yaml || has_flow_mapping(content)) {
        return Lines::Withheld;
    }
    let kustomization = role == Some(ManifestFileRole::Kustomization);
    let values = role == Some(ManifestFileRole::HelmValues);
    if values && (!yaml || has_flow_mapping(content)) {
        return Lines::Withheld;
    }
    let hides = |key: &str| {
        (secret && matches!(key, "data" | "stringData"))
            || (secret && key.ends_with("last-applied-configuration"))
            || (kustomization && (key == "literals" || (secret && key == "value")))
            || (values && is_sensitive_name(key))
    };
    let named = if values {
        named_values(content)
    } else {
        HashSet::new()
    };
    let mut hidden = false;
    // The indent of the hidden key whose nested lines are hidden too.
    let mut below: Option<usize> = None;
    let lines = content
        .lines()
        .enumerate()
        .map(|(index, line)| {
            let body = line.trim_start();
            let indent = line.len() - body.len();
            if let Some(parent) = below {
                let nested = body.is_empty()
                    || indent > parent
                    || (indent == parent && body.starts_with("- "));
                if nested {
                    return SharedString::from(if body.is_empty() {
                        String::new()
                    } else {
                        format!("{}{HIDDEN}", " ".repeat(indent))
                    });
                }
                below = None;
            }
            let Some((column, key, rest)) = key(line) else {
                return line.replace('\t', "    ").into();
            };
            if !hides(key) && !named.contains(&index) {
                return line.replace('\t', "    ").into();
            }
            hidden = true;
            below = Some(column);
            let head = &line[..line.len() - rest.len()];
            if rest.trim().is_empty() {
                head.trim_end().to_owned().into()
            } else {
                format!("{} {HIDDEN}", head.trim_end()).into()
            }
        })
        .collect();
    Lines::Shown { lines, hidden }
}

/// A values comparison reads the same local files, so a value that the source hides stays hidden
/// there too. The backend has the same rule, and an older server can have a shorter word list.
pub(super) fn conceal_value(field: &mut ManifestFieldChange) {
    if !field.redacted && is_sensitive_name(&field.path) {
        field.left = None;
        field.right = None;
        field.redacted = true;
    }
}

/// The role by name, for a file that no preview has classified yet.
fn guess_role(name: &str) -> Option<ManifestFileRole> {
    if name.starts_with("values") {
        Some(ManifestFileRole::HelmValues)
    } else if matches!(
        name,
        "kustomization.yaml" | "kustomization.yml" | "Kustomization"
    ) {
        Some(ManifestFileRole::Kustomization)
    } else {
        None
    }
}

/// The column, name and rest of a line's mapping key, also below list dashes and in a comment.
fn key(line: &str) -> Option<(usize, &str, &str)> {
    let mut body = line.trim_start();
    while let Some(item) = body.strip_prefix("- ").or(body.strip_prefix('#')) {
        body = item.trim_start();
    }
    let column = line.len() - body.len();
    let (name, rest) = match body.chars().next()? {
        quote @ ('"' | '\'') => {
            let (name, rest) = body[1..].split_once(quote)?;
            (name, rest.trim_start().strip_prefix(':')?)
        }
        _ => {
            let (name, rest) = body.split_once(':')?;
            (name.trim_end(), rest)
        }
    };
    Some((column, name, rest))
}

/// The lines with the `value` of a mapping whose `name` is sensitive, as in a list of environment
/// variables.
fn named_values(content: &str) -> HashSet<usize> {
    #[derive(Default)]
    struct Mapping {
        sensitive: bool,
        values: Vec<usize>,
    }
    let mut found = HashSet::new();
    // Open mappings by column. A comment does not end the mapping around it, so comments have
    // their own.
    let (mut text, mut comments) = (BTreeMap::new(), BTreeMap::new());
    for (index, line) in content.lines().enumerate() {
        let Some((column, key, rest)) = key(line) else {
            continue;
        };
        let open: &mut BTreeMap<usize, Mapping> = if line.trim_start().starts_with('#') {
            &mut comments
        } else {
            &mut text
        };
        open.retain(|other, _| *other <= column);
        // A dash starts the next item of the list.
        if line[..column].contains('-') {
            open.remove(&column);
        }
        let mapping = open.entry(column).or_default();
        if key == "name" && is_sensitive_name(rest) {
            mapping.sensitive = true;
        }
        if key == "value" {
            mapping.values.push(index);
        }
        // The name can come after the value.
        if mapping.sensitive {
            found.extend(mapping.values.drain(..));
        }
    }
    found
}

/// Finds `kind: Secret` however it is quoted or laid out. Kinds that start with `Secret` count too.
fn declares_secret(content: &str) -> bool {
    let compact: String = content
        .chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '"' | '\''))
        .collect();
    compact.contains("kind:Secret") || compact.contains("kind:!!strSecret")
}

/// A mapping written as `{a: b}`, where one line can hold several keys. An empty one and a
/// template action are none.
fn has_flow_mapping(content: &str) -> bool {
    content
        .replace("{{", "")
        .replace("}}", "")
        .replace("{}", "")
        .contains('{')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(path: &str, content: &str, role: Option<ManifestFileRole>) -> String {
        match conceal(path, content, role) {
            Lines::Shown { lines, .. } => lines.join("\n"),
            Lines::Withheld => "withheld".into(),
        }
    }

    #[test]
    fn a_secret_keeps_its_lines_and_loses_its_values() {
        let secret = "kind: Secret\nmetadata:\n  name: a\nstringData:\n  token: s3cret\n  pem: |\n    s3cret\n\n    s3cret\ntype: Opaque\n";
        let text = shown("a.yaml", secret, None);
        assert!(!text.contains("s3cret"));
        // The panel opens at a line number, so no line may go.
        assert_eq!(text.lines().count(), secret.lines().count());
        assert!(text.contains("  name: a") && text.contains("type: Opaque"));
        for quoted in [
            "- \"kind\": \"Secret\"\n  \"data\":\n    a: s3cret\n",
            "kind:   'Secret'\ndata: &x\n  a: s3cret\n",
            "metadata:\n  annotations:\n    kubectl.kubernetes.io/last-applied-configuration: |\n      s3cret\nkind: Secret\n",
        ] {
            assert!(
                !shown("a.yaml", quoted, None).contains("s3cret"),
                "{quoted}"
            );
        }
    }

    #[test]
    fn a_layout_that_cannot_be_checked_by_line_is_withheld() {
        for (path, content) in [
            ("a.yaml", "{kind: Secret, data: {a: s3cret}}"),
            ("a.json", "{\"kind\": \"Secret\"}"),
            ("app.env", "TOKEN=s3cret"),
            ("ca.txt", "s3cret"),
        ] {
            assert_eq!(shown(path, content, None), "withheld", "{path}");
        }
        assert_ne!(shown("a.json", "{\"kind\": \"Service\"}", None), "withheld");
    }

    #[test]
    fn values_and_generator_literals_are_hidden() {
        let values =
            "replicaCount: 3\ndatabase:\n  password: s3cret\nauth:\n  - user: s3cret\nhosts: []\n";
        let text = shown("values.yaml", values, Some(ManifestFileRole::HelmValues));
        assert!(!text.contains("s3cret"));
        assert_eq!(shown("a/values-prod.yaml", values, None), text);
        assert!(text.contains("replicaCount: 3") && text.contains("hosts: []"));
        let kustomization =
            "secretGenerator:\n- name: a\n  literals:\n  - token=s3cret\nresources:\n- a.yaml\n";
        let role = Some(ManifestFileRole::Kustomization);
        let text = shown("kustomization.yaml", kustomization, role);
        assert!(!text.contains("s3cret") && text.contains("- a.yaml"));
    }

    #[test]
    fn a_value_is_hidden_by_the_name_next_to_it() {
        // Read when the test runs: the compiler cache does not know files outside `rust/`.
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/kubernetes/manifest-sensitive-names.json"
        );
        let shared: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let cases = shared["values"].as_array().unwrap();
        assert!(!cases.is_empty());
        for case in cases {
            let text = shown("values.yaml", case["text"].as_str().unwrap(), None);
            assert_eq!(text, case["shown"].as_str().unwrap());
        }
    }

    #[test]
    fn a_values_comparison_hides_what_the_source_hides() {
        let field = |path: &str, left: &str, redacted: bool| ManifestFieldChange {
            path: path.into(),
            left: (!redacted).then(|| left.into()),
            right: None,
            redacted,
        };
        // The parent key makes it sensitive, as in the source.
        let mut user = field("auth.user", "s3cret", false);
        conceal_value(&mut user);
        assert_eq!(user, field("auth.user", "", true));
        let mut replicas = field("replicaCount", "1", false);
        conceal_value(&mut replicas);
        assert_eq!(replicas, field("replicaCount", "1", false));
    }
}
