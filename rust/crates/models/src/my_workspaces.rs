//! A person's saved workspaces on the server, `workspaces.kubecove.io` (ADR 0056).
//!
//! A document is the JSON that the web client saves in a browser. The server reads only its
//! `id` and `name`, so fields from a newer client survive.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Bounds one stored document, serialized.
pub const MAX_WORKSPACE_BYTES: usize = 64 * 1024;
/// Bounds how many workspaces one person keeps on a server.
pub const MAX_WORKSPACES_PER_USER: usize = 100;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MyWorkspace {
    pub id: String,
    pub document: Value,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MyWorkspaces {
    /// `false` where no person is identified, or the deployment has no place to keep
    /// workspaces. The client then saves them itself.
    pub available: bool,
    pub workspaces: Vec<MyWorkspace>,
}

/// One client's change. The server merges it with what other clients saved since `base`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MyWorkspaceUpdate {
    pub id: String,
    /// The document this change started from. `None` creates the workspace.
    #[serde(default)]
    pub base: Option<Value>,
    pub document: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "camelCase")]
pub enum MyWorkspaceSaved {
    /// What is stored now, with other clients' changes to other fields.
    Saved { document: Value },
    /// Another client changed the same field. Nothing was saved.
    Conflict { document: Value },
    /// Another client deleted the workspace. Nothing was saved.
    Deleted,
}
