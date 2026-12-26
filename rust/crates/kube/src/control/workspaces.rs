//! `workspaces.kubecove.io`: each person's saved workspaces (ADR 0056). `KubeCove`'s own
//! account stores them, because people hold no Kubernetes permission for them. Every method
//! takes the caller's verified `User` and reaches only objects that this `User` owns.

use super::{UserRecord, answer, bounded};
use crate::commands::{
    identity::workspace_object_name,
    kubecove_users::{USERS_GROUP, USERS_KIND, USERS_VERSION},
};
use crate::models::{
    AppError, AppErrorKind, MAX_WORKSPACE_BYTES, MAX_WORKSPACES_PER_USER, MyWorkspace,
    MyWorkspaceSaved, MyWorkspaceUpdate,
};
use futures_util::future::BoxFuture;
use kube::{
    Client,
    api::{
        Api, ApiResource, DeleteParams, DynamicObject, GroupVersionKind, ListParams, PostParams,
        Preconditions,
    },
};
use serde_json::{Map, Value, json};

const KIND: &str = "Workspace";
const PLURAL: &str = "workspaces";
const USER_LABEL: &str = "kubecove.io/user";
const MAX_ID_BYTES: usize = 128;
/// How often a save merges again after another client saved first.
const SAVE_ATTEMPTS: usize = 5;

/// Where workspaces are kept, so tests can stand in for Kubernetes.
pub trait WorkspaceSource: Send + Sync {
    fn list<'a>(
        &'a self,
        owner: &'a UserRecord,
    ) -> BoxFuture<'a, Result<Vec<MyWorkspace>, AppError>>;
    fn save<'a>(
        &'a self,
        owner: &'a UserRecord,
        update: MyWorkspaceUpdate,
    ) -> BoxFuture<'a, Result<MyWorkspaceSaved, AppError>>;
    /// Deleting a workspace that is already gone succeeds.
    fn delete<'a>(
        &'a self,
        owner: &'a UserRecord,
        id: &'a str,
    ) -> BoxFuture<'a, Result<(), AppError>>;
}

pub struct WorkspaceClient {
    api: Api<DynamicObject>,
    namespace: String,
}

fn invalid(message: impl Into<String>) -> AppError {
    AppError::new(message, AppErrorKind::Validation)
}

/// Checks what the server relies on. Clients validate the rest when they read a document.
pub fn check_update(update: &MyWorkspaceUpdate) -> Result<(), AppError> {
    let id = &update.id;
    if id.is_empty() || id.len() > MAX_ID_BYTES || !id.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(invalid("the workspace has an invalid ID"));
    }
    let text = |key: &str| update.document.get(key).and_then(Value::as_str);
    if text("id") != Some(id) {
        return Err(invalid("the workspace document has a different ID"));
    }
    if text("name").is_none_or(|name| name.trim().is_empty()) {
        return Err(invalid("the workspace has no name"));
    }
    check_size(&update.document)
}

fn check_size(document: &Value) -> Result<(), AppError> {
    if document.to_string().len() > MAX_WORKSPACE_BYTES {
        return Err(invalid(format!(
            "This workspace is larger than {} KiB. Remove saved views, reviews or port forwards from it.",
            MAX_WORKSPACE_BYTES / 1024
        )));
    }
    Ok(())
}

/// Combines one client's change since `base` with `stored`. `None` when both changed the
/// same field to different values.
pub fn merge(base: Option<&Value>, mine: &Value, stored: &Value) -> Option<Value> {
    let empty = Map::new();
    let base = base.and_then(Value::as_object).unwrap_or(&empty);
    merge_fields(base, mine.as_object()?, stored.as_object()?).map(Value::Object)
}

fn merge_fields(
    base: &Map<String, Value>,
    mine: &Map<String, Value>,
    stored: &Map<String, Value>,
) -> Option<Map<String, Value>> {
    let mut merged = stored.clone();
    for key in base
        .keys()
        .chain(mine.keys().filter(|key| !base.contains_key(*key)))
    {
        let (was, now, theirs) = (base.get(key), mine.get(key), stored.get(key));
        if now == was || now == theirs {
            continue;
        }
        let next = if theirs == was || matches!(key.as_str(), "updatedAt" | "recent") {
            // The recent list and edit time follow whoever worked last.
            now.cloned()
        } else if let ("entryPoints", Some(Value::Object(now)), Some(Value::Object(theirs))) =
            (key.as_str(), now, theirs)
        {
            let mut entries = was.and_then(Value::as_object).cloned().unwrap_or_default();
            // Both clients fill in missing lists on the first pin or visit. An empty
            // default must not erase a concurrent visit or conflict with a new pin.
            for list in ["pinned", "recent"] {
                if now.get(list).is_some_and(Value::is_array)
                    && theirs.get(list).is_some_and(Value::is_array)
                {
                    entries.entry(list).or_insert_with(|| json!([]));
                }
            }
            Some(Value::Object(merge_fields(&entries, now, theirs)?))
        } else {
            return None;
        };
        match next {
            Some(value) => merged.insert(key.clone(), value),
            None => merged.remove(key),
        };
    }
    Some(merged)
}

/// Whether `object` belongs to exactly this `User` object, not to an earlier one that had
/// the same name.
fn owned_by(object: &DynamicObject, owner: &UserRecord) -> bool {
    object
        .data
        .pointer("/spec/user")
        .and_then(Value::as_str)
        .is_some_and(|user| user == owner.name)
        && object
            .metadata
            .owner_references
            .iter()
            .flatten()
            .any(|reference| reference.kind == USERS_KIND && reference.uid == owner.uid)
}

fn read(object: &DynamicObject, owner: &UserRecord) -> Option<MyWorkspace> {
    let id = object.data.pointer("/spec/id")?.as_str()?;
    let document = object.data.pointer("/spec/document")?;
    // The name is a hash of the owner and ID, so a copied or renamed object is ignored.
    (owned_by(object, owner)
        && object.metadata.name.as_deref() == Some(&workspace_object_name(&owner.name, id))
        && document.get("id").and_then(Value::as_str) == Some(id))
    .then(|| MyWorkspace {
        id: id.to_owned(),
        document: document.clone(),
    })
}

impl WorkspaceClient {
    pub(super) fn new(client: Client, namespace: &str) -> Self {
        let resource = ApiResource::from_gvk_with_plural(
            &GroupVersionKind::gvk(USERS_GROUP, USERS_VERSION, KIND),
            PLURAL,
        );
        Self {
            api: Api::namespaced_with(client, namespace, &resource),
            namespace: namespace.to_owned(),
        }
    }

    fn of(owner: &UserRecord) -> ListParams {
        ListParams::default().labels(&format!("{USER_LABEL}={}", owner.name))
    }

    async fn stored(
        &self,
        owner: &UserRecord,
        name: &str,
    ) -> Result<Option<DynamicObject>, AppError> {
        let object = bounded(self.api.get_opt(name)).await?;
        if object
            .as_ref()
            .is_some_and(|object| !owned_by(object, owner))
        {
            return Err(invalid(
                "This workspace belongs to a KubeCove user that was deleted. Try again in a minute.",
            ));
        }
        Ok(object)
    }

    fn object(
        &self,
        owner: &UserRecord,
        name: &str,
        update: &MyWorkspaceUpdate,
    ) -> Result<DynamicObject, AppError> {
        serde_json::from_value(json!({
            "apiVersion": format!("{USERS_GROUP}/{USERS_VERSION}"),
            "kind": KIND,
            "metadata": {
                "name": name,
                "namespace": self.namespace,
                "labels": { USER_LABEL: owner.name },
                // Kubernetes deletes the workspaces together with their user.
                "ownerReferences": [{
                    "apiVersion": format!("{USERS_GROUP}/{USERS_VERSION}"),
                    "kind": USERS_KIND,
                    "name": owner.name,
                    "uid": owner.uid,
                }],
            },
            "spec": { "user": owner.name, "id": update.id, "document": update.document },
        }))
        .map_err(|error| {
            AppError::new("failed to build a Workspace", AppErrorKind::Serialization)
                .with_source(error)
        })
    }

    async fn list_owned(&self, owner: &UserRecord) -> Result<Vec<MyWorkspace>, AppError> {
        let mut params = Self::of(owner).limit(100);
        let mut workspaces = Vec::new();
        loop {
            let page = bounded(self.api.list(&params)).await?;
            workspaces.extend(page.items.iter().filter_map(|object| read(object, owner)));
            match page.metadata.continue_.filter(|token| !token.is_empty()) {
                Some(token) => params = params.continue_token(&token),
                None => return Ok(workspaces),
            }
        }
    }

    async fn save_owned(
        &self,
        owner: &UserRecord,
        update: MyWorkspaceUpdate,
    ) -> Result<MyWorkspaceSaved, AppError> {
        check_update(&update)?;
        let name = workspace_object_name(&owner.name, &update.id);
        for _ in 0..SAVE_ATTEMPTS {
            let stored = match self.stored(owner, &name).await? {
                None if update.base.is_some() => return Ok(MyWorkspaceSaved::Deleted),
                None => {
                    let kept = bounded(self.api.list_metadata(&Self::of(owner))).await?;
                    if kept.items.len() >= MAX_WORKSPACES_PER_USER {
                        return Err(invalid(format!(
                            "You already have {MAX_WORKSPACES_PER_USER} saved workspaces on this server. Delete one first."
                        )));
                    }
                    let object = self.object(owner, &name, &update)?;
                    match answer(self.api.create(&PostParams::default(), &object)).await? {
                        // Another client created it since the read.
                        Err(kube::Error::Api(status)) if status.code == 409 => continue,
                        result => result?,
                    }
                }
                Some(mut object) => {
                    let current = object
                        .data
                        .pointer("/spec/document")
                        .cloned()
                        .unwrap_or(Value::Null);
                    let Some(merged) = merge(update.base.as_ref(), &update.document, &current)
                    else {
                        return Ok(MyWorkspaceSaved::Conflict { document: current });
                    };
                    if merged == current {
                        return Ok(MyWorkspaceSaved::Saved { document: merged });
                    }
                    check_size(&merged)?;
                    object.data["spec"]["document"] = merged;
                    let params = PostParams::default();
                    match answer(self.api.replace(&name, &params, &object)).await? {
                        // Another client changed or deleted it since the read.
                        Err(kube::Error::Api(status)) if matches!(status.code, 404 | 409) => {
                            continue;
                        }
                        result => result?,
                    }
                }
            };
            let document = stored
                .data
                .pointer("/spec/document")
                .cloned()
                .unwrap_or_default();
            return Ok(MyWorkspaceSaved::Saved { document });
        }
        Err(AppError::new(
            "Other clients keep changing this workspace. Try again.",
            AppErrorKind::Cluster,
        ))
    }

    async fn delete_owned(&self, owner: &UserRecord, id: &str) -> Result<(), AppError> {
        let name = workspace_object_name(&owner.name, id);
        let Some(object) = self.stored(owner, &name).await? else {
            return Ok(());
        };
        let params = DeleteParams {
            preconditions: Some(Preconditions {
                uid: object.metadata.uid,
                resource_version: None,
            }),
            ..DeleteParams::default()
        };
        match answer(self.api.delete(&name, &params)).await? {
            Err(kube::Error::Api(status)) if status.code == 404 => Ok(()),
            result => Ok(result.map(|_| ())?),
        }
    }
}

impl WorkspaceSource for WorkspaceClient {
    fn list<'a>(
        &'a self,
        owner: &'a UserRecord,
    ) -> BoxFuture<'a, Result<Vec<MyWorkspace>, AppError>> {
        Box::pin(self.list_owned(owner))
    }

    fn save<'a>(
        &'a self,
        owner: &'a UserRecord,
        update: MyWorkspaceUpdate,
    ) -> BoxFuture<'a, Result<MyWorkspaceSaved, AppError>> {
        Box::pin(self.save_owned(owner, update))
    }

    fn delete<'a>(
        &'a self,
        owner: &'a UserRecord,
        id: &'a str,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(self.delete_owned(owner, id))
    }
}

#[cfg(test)]
#[path = "workspaces_tests.rs"]
mod tests;
