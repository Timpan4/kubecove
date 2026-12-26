//! Turns the documents of a file into objects, the way kustomize reads resources and patches.

use super::field_path::Problem;
use super::yaml::{Document, YamlFailure, parse_documents};
use crate::commands::helpers::YamlBudget;
use crate::models::ManifestDiagnosticCode as Code;
use serde_json::Value;
use std::collections::VecDeque;

pub(super) struct ObjectProblem {
    pub code: Code,
    pub line: u32,
    pub message: Problem,
}

impl From<YamlFailure> for ObjectProblem {
    fn from(failure: YamlFailure) -> Self {
        Self {
            code: failure.code,
            line: failure.line,
            message: failure.message,
        }
    }
}

/// Every object in `text`. The items of a list come after the other documents.
pub(super) fn parse_objects(
    text: &str,
    budget: &mut YamlBudget,
) -> Result<Vec<Document>, ObjectProblem> {
    expand(parse_documents(text, budget)?)
}

pub(super) fn expand(documents: Vec<Document>) -> Result<Vec<Document>, ObjectProblem> {
    let mut objects = Vec::with_capacity(documents.len());
    let mut waiting = VecDeque::from(documents);
    while let Some(Document { line, mut value }) = waiting.pop_front() {
        let problem = |message| ObjectProblem {
            code: Code::IdentityMissing,
            line,
            message,
        };
        let Value::Object(fields) = &mut value else {
            return Err(problem("A document is not a Kubernetes object."));
        };
        if fields.is_empty() {
            continue;
        }
        let kind = match fields.get("kind") {
            Some(Value::String(kind)) if !kind.is_empty() => kind.as_str(),
            _ => return Err(problem("An object has no kind.")),
        };
        if kind.ends_with("List") && fields.contains_key("items") {
            match fields.remove("items") {
                Some(Value::Array(items)) => {
                    waiting.extend(items.into_iter().map(|value| Document { line, value }));
                }
                Some(Value::Null) => {}
                _ => return Err(problem("The items of a list object must be a list.")),
            }
            continue;
        }
        let name = value.pointer("/metadata/name").and_then(Value::as_str);
        if name.is_none_or(str::is_empty) {
            return Err(problem("An object has no metadata.name."));
        }
        objects.push(Document { line, value });
    }
    Ok(objects)
}
