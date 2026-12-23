//! Paths to one value in an object, in the bounded subset that declared columns use.

use super::printer_path::{Step, find, parse};
use serde_json::Value;

#[derive(Debug, PartialEq, Eq)]
pub struct FieldPath(Vec<Step>);

impl FieldPath {
    /// `None` when the path uses more than the supported subset.
    pub fn parse(path: &str) -> Option<Self> {
        parse(path).map(Self)
    }

    pub fn find<'a>(&self, value: &'a Value) -> Option<&'a Value> {
        find(value, &self.0)
    }

    /// The field the path starts at, if it starts at one.
    pub fn root(&self) -> Option<&str> {
        match self.0.first()? {
            Step::Field(name) => Some(name),
            _ => None,
        }
    }

    /// Whether the path goes through a field with this name at any depth.
    pub fn passes(&self, field: &str) -> bool {
        self.0.iter().any(|step| match step {
            Step::Field(name) => name == field,
            Step::Matching { path, .. } => path.iter().any(|name| name == field),
            Step::Index(_) => false,
        })
    }
}
