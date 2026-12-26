//! YAML documents with the line they start at. Shared by plain manifests and Kustomize inputs.
use crate::commands::helpers::{YamlBudget, YamlReadError, parse_yaml};
use crate::models::{
    ManifestDiagnostic, ManifestDiagnosticCode, ManifestDiagnosticSeverity, PlanItemOrigin,
    redact_sensitive_detail,
};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
pub struct Document {
    pub value: Value,
    /// The first line with content, counted from 1 in the file.
    pub line: u32,
}

/// Every document of a file. Empty documents are left out. A document that cannot be read
/// becomes a diagnostic, and the others are still returned. After the limit of `budget` the whole
/// file is left out.
pub fn parse_documents(
    path: &str,
    text: &str,
    budget: &mut YamlBudget,
) -> (Vec<Document>, Vec<ManifestDiagnostic>) {
    let mut documents = Vec::new();
    let mut diagnostics = Vec::new();
    for (start, part) in split(text) {
        match parse(part, budget) {
            Ok(Value::Null) => {}
            Ok(value) => documents.push(Document {
                value,
                line: start + content_offset(part),
            }),
            Err(Failure::TooLarge) => {
                documents.clear();
                diagnostics.push(diagnostic(
                    ManifestDiagnosticSeverity::Error,
                    ManifestDiagnosticCode::LimitExceeded,
                    "The YAML of this project expands to more data than KubeCove reads, so this file was left out.",
                    Some(origin(path, start)),
                ));
                break;
            }
            Err(Failure::Invalid(message, line)) => diagnostics.push(diagnostic(
                ManifestDiagnosticSeverity::Error,
                ManifestDiagnosticCode::YamlError,
                format!("This YAML could not be read: {message}."),
                Some(origin(path, start + line.saturating_sub(1))),
            )),
        }
    }
    (documents, diagnostics)
}

/// The line of a dotted field, such as `spec.replicas`, below `document_line`. Falls back to the
/// deepest parent that is found. Sequence items such as `[0]` and `[name=api]` end the search.
pub fn field_line(text: &str, document_line: u32, field: &str) -> u32 {
    let mut line = document_line;
    let mut indent = None;
    let mut rest = text
        .lines()
        .enumerate()
        .skip(document_line.saturating_sub(1) as usize)
        .take_while(|(index, content)| *index < document_line as usize || !is_separator(content));
    for segment in field.split('.') {
        let key = segment.split('[').next().unwrap_or(segment);
        let mut found = None;
        let mut level = None;
        for (index, content) in rest.by_ref() {
            let trimmed = content.trim_start();
            if trimmed.is_empty() || trimmed.starts_with('#') || is_separator(content) {
                continue;
            }
            let depth = content.len() - trimmed.len();
            if indent.is_some_and(|parent| depth <= parent) {
                return line;
            }
            let level = *level.get_or_insert(depth);
            if depth == level && names_key(trimmed, key) {
                found = Some((index, depth));
                break;
            }
        }
        let Some((index, depth)) = found else {
            return line;
        };
        line = u32::try_from(index + 1).unwrap_or(u32::MAX);
        indent = Some(depth);
        if key.len() != segment.len() {
            return line;
        }
    }
    line
}

fn names_key(content: &str, key: &str) -> bool {
    let unquoted = content.trim_start_matches(['"', '\'']);
    unquoted
        .strip_prefix(key)
        .is_some_and(|rest| rest.trim_start_matches(['"', '\'']).starts_with(':'))
}

pub fn origin(path: &str, line: u32) -> PlanItemOrigin {
    PlanItemOrigin {
        path: path.to_owned(),
        line: Some(line),
    }
}

pub fn diagnostic(
    severity: ManifestDiagnosticSeverity,
    code: ManifestDiagnosticCode,
    message: impl Into<String>,
    origin: Option<PlanItemOrigin>,
) -> ManifestDiagnostic {
    ManifestDiagnostic {
        severity,
        code,
        message: message.into(),
        origin,
        field_path: None,
        object: None,
    }
}

enum Failure {
    TooLarge,
    /// The message and the line in the document.
    Invalid(String, u32),
}

/// YAML values first, because JSON would drop duplicate keys.
fn parse(text: &str, budget: &mut YamlBudget) -> Result<Value, Failure> {
    let invalid = |message: &str| Failure::Invalid(message.to_owned(), 1);
    let mut documents = parse_yaml(text, budget).map_err(|error| match error {
        YamlReadError::TooLarge => Failure::TooLarge,
        YamlReadError::Invalid(error) => {
            let line = error.location().map_or(1, |location| location.line());
            let message = error.to_string();
            let message = message.split(" at line ").next().unwrap_or("invalid YAML");
            Failure::Invalid(
                redact_sensitive_detail(message),
                u32::try_from(line).unwrap_or(1),
            )
        }
    })?;
    if documents.len() > 1 {
        return Err(invalid("documents must be separated by ---"));
    }
    documents.pop().map_or(Ok(Value::Null), |value| {
        serde_json::to_value(value).map_err(|_| invalid("mapping keys must be strings"))
    })
}

/// Document texts and the line each starts at. `---` in column 0 always ends a document, also
/// inside a block scalar.
fn split(text: &str) -> Vec<(u32, &str)> {
    let mut parts = Vec::new();
    let (mut start, mut start_line, mut offset) = (0, 1, 0);
    for (index, line) in text.split_inclusive('\n').enumerate() {
        if is_separator(line) && offset > start {
            parts.push((start_line, &text[start..offset]));
            start = offset;
            start_line = u32::try_from(index + 1).unwrap_or(u32::MAX);
        }
        offset += line.len();
    }
    parts.push((start_line, &text[start..]));
    parts
}

fn is_separator(line: &str) -> bool {
    line.strip_prefix("---")
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
}

/// Lines before the first content, such as `---`, comments and blank lines.
fn content_offset(text: &str) -> u32 {
    let skipped = text
        .lines()
        .take_while(|line| {
            let trimmed = line.trim();
            trimmed.is_empty() || trimmed == "---" || trimmed.starts_with(['#', '%'])
        })
        .count();
    u32::try_from(skipped).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_broken_document_keeps_its_line_and_the_other_documents() {
        let text = "# first\n---\na: 1\n---\nb: 1\nc: d: e\n---\n\nz: 3\n";
        let (documents, diagnostics) = parse_documents("a.yaml", text, &mut YamlBudget::default());
        assert_eq!(
            documents,
            [
                Document {
                    value: json!({"a": 1}),
                    line: 3
                },
                Document {
                    value: json!({"z": 3}),
                    line: 9
                }
            ]
        );
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].origin, Some(origin("a.yaml", 6)));
    }

    #[test]
    fn duplicate_keys_are_refused() {
        let (documents, diagnostics) =
            parse_documents("a.yaml", "a: 1\na: 2\n", &mut YamlBudget::default());
        assert_eq!(documents.len(), 0);
        assert_eq!(diagnostics[0].code, ManifestDiagnosticCode::YamlError);
    }

    /// Two million values in about eight kilobytes.
    #[test]
    fn a_file_that_aliases_make_huge_is_left_out_and_so_are_the_files_after_it() {
        let text = format!(
            "kind: A\n---\na: &a [{}]\nb: [{}]\n",
            "x,".repeat(1000),
            "*a,".repeat(2000)
        );
        let mut budget = YamlBudget::default();
        for (path, text, line) in [("a.yaml", text.as_str(), 2), ("b.yaml", "kind: B\n", 1)] {
            let (documents, diagnostics) = parse_documents(path, text, &mut budget);
            assert_eq!(documents.len(), 0);
            assert_eq!(diagnostics.len(), 1);
            assert_eq!(diagnostics[0].code, ManifestDiagnosticCode::LimitExceeded);
            assert_eq!(diagnostics[0].origin, Some(origin(path, line)));
        }
    }

    #[test]
    fn a_field_is_found_in_its_own_parent_and_document() {
        let text = "metadata:\n  name: x\nspec:\n  template:\n    replicas: 9\n  replicas: 2\n---\nspec:\n  replicas: 5\n";
        assert_eq!(field_line(text, 1, "spec.replicas"), 6);
        assert_eq!(field_line(text, 8, "spec.replicas"), 9);
        assert_eq!(field_line(text, 1, "spec.missing"), 3);
        assert_eq!(field_line(text, 1, "missing"), 1);
    }
}
