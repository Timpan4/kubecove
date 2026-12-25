//! Workspaces that the server keeps for the signed-in person (ADR 0056), as the web client's
//! `SavedWorkspace` JSON. The desktop shows a part of that JSON. A [`Link`] projects what it
//! shows before and after a change, so the server's merge keeps every field it never touched.

use super::{SavedKind, SavedWorkspace, shortcuts};
use crate::preferences::{Document, SavedForward, parse_web_workspace};
use crate::rbac::review::Disposition;
use kubecove_lib::models::MyWorkspaceUpdate;
use serde_json::{Map, Value, json};

/// `Inspector::preset_key`.
fn preset_key(source: &str, context: &str, name: &str) -> String {
    serde_json::to_string(&(Some(source), context, name)).expect("string tuple")
}

/// Removes everything `document` holds about one workspace.
pub fn forget(document: &mut Document, id: u64, source: &str) {
    if let Some(index) = document.workspaces.iter().position(|saved| saved.id == id) {
        let saved = document.workspaces.remove(index);
        // Workspaces with one name share their port forwards.
        if !document
            .workspaces
            .iter()
            .any(|other| other.name == saved.name)
        {
            for context in saved.contexts() {
                document
                    .saved_forward_presets
                    .remove(&preset_key(source, context, &saved.name));
            }
        }
    }
    document.workspace_documents.remove(&id);
    document.workspace_entry_points.remove(&id);
    document.named_views.remove(&id);
}

/// Shows a stored workspace under `id`, replacing what was there. `false`, with nothing
/// changed, when this version cannot open it.
pub fn adopt(document: &mut Document, id: u64, updated: u64, stored: &Value, source: &str) -> bool {
    let Some(parsed) = parse_web_workspace(stored) else {
        return false;
    };
    let position = document.workspaces.iter().position(|saved| saved.id == id);
    forget(document, id, source);
    let saved = SavedWorkspace {
        id,
        name: parsed.name,
        context: parsed.context,
        group: parsed.group,
        group_name: parsed.group_name,
        namespaces: parsed.namespaces,
        kinds: parsed.kinds,
        updated,
        reviews: parsed.reviews,
    };
    if !parsed.port_forwards.is_empty() {
        let key = preset_key(source, &saved.context, &saved.name);
        let shared = document.saved_forward_presets.entry(key).or_default();
        for forward in parsed.port_forwards {
            if !shared.iter().any(|known| json!(known) == json!(forward)) {
                shared.push(forward);
            }
        }
    }
    if let Some(retained) = parsed.retained_document {
        document.workspace_documents.insert(id, retained);
    }
    if !parsed.entries.pinned.is_empty() || !parsed.entries.recent.is_empty() {
        document.workspace_entry_points.insert(id, parsed.entries);
    }
    if let Some(views) = stored.get("namedViews").and_then(Value::as_array)
        && !views.is_empty()
    {
        document.named_views.insert(id, views.clone());
    }
    let position = position.unwrap_or(document.workspaces.len());
    document.workspaces.insert(position, saved);
    true
}

/// One workspace of the account and the copy the desktop shows.
#[derive(Clone, Debug)]
pub struct Link {
    pub account_id: String,
    /// The stored document, for the parts of a changed field that the desktop does not show.
    stored: Value,
    /// The projection that local changes started from. `None` until the server has it.
    base: Option<Value>,
    /// The creation time of a workspace that started here.
    created: String,
}

impl Link {
    pub fn new(account_id: String, created: String) -> Self {
        Self {
            account_id,
            stored: Value::Null,
            base: None,
            created,
        }
    }

    /// Takes `stored` as the state both sides share, after [`adopt`] applied it.
    pub fn settle(&mut self, stored: Value, document: &Document, id: u64, source: &str) {
        self.stored = stored;
        self.base = self.project(document, id, source);
    }

    /// The server has `sent`, but the desktop has moved on. The next change starts from there.
    pub fn sent(&mut self, sent: &MyWorkspaceUpdate) {
        let mut base = sent.document.clone();
        if let Some(base) = base.as_object_mut() {
            base.remove("updatedAt");
        }
        self.base = Some(base);
    }

    /// Computes the shared state again after the desktop's shared port forwards changed.
    pub fn rebase(&mut self, document: &Document, id: u64, source: &str) {
        self.base = self.project(document, id, source);
    }

    /// Whether this is the stored document the desktop already shows.
    pub fn holds(&self, stored: &Value) -> bool {
        self.stored == *stored
    }

    /// Whether `stored` selects another cluster, namespace or kind than the shown one.
    pub fn moves(&self, stored: &Value) -> bool {
        self.stored.get("scope") != stored.get("scope")
    }

    /// Whether another client's scope was merged into the change that was sent.
    pub fn sends_other_scope(&self, sent: &MyWorkspaceUpdate, stored: &Value) -> bool {
        sent.document.get("scope") != stored.get("scope")
    }

    pub fn is_stored(&self) -> bool {
        self.base.is_some()
    }

    /// Whether the desktop shows exactly what `sent` carried.
    pub fn still_shows(
        &self,
        sent: &MyWorkspaceUpdate,
        document: &Document,
        id: u64,
        source: &str,
    ) -> bool {
        self.project(document, id, source).is_some_and(|mut now| {
            now["updatedAt"] = sent.document["updatedAt"].clone();
            now == sent.document
        })
    }

    /// The unsaved change, or `None` when the server has what the desktop shows.
    pub fn change(
        &self,
        document: &Document,
        id: u64,
        source: &str,
        now: &str,
    ) -> Option<MyWorkspaceUpdate> {
        let mut mine = self.project(document, id, source)?;
        if self.base.as_ref() == Some(&mine) {
            return None;
        }
        mine["updatedAt"] = json!(now);
        Some(MyWorkspaceUpdate {
            id: self.account_id.clone(),
            base: self.base.clone(),
            document: mine,
        })
    }

    /// What the desktop shows, as the web client writes it.
    fn project(&self, document: &Document, id: u64, source: &str) -> Option<Value> {
        let saved = document.workspaces.iter().find(|saved| saved.id == id)?;
        let retained = document.workspace_documents.get(&id);
        let shortcuts = retained
            .and_then(|retained| retained.pointer("/spec/shortcuts"))
            .cloned()
            .unwrap_or_else(|| json!(shortcuts::generated(saved, None)));
        let entries = document
            .workspace_entry_points
            .get(&id)
            .cloned()
            .unwrap_or_default();
        let mut record = json!({
            "id": self.account_id,
            "name": saved.name,
            "scope": self.scope(saved),
            "shortcuts": shortcuts,
            "portForwards": self.forwards(document, saved, source),
            "rbacReviews": saved.reviews.iter().map(|review| json!({
                "clusterContext": review.cluster_context,
                "objectKey": review.object_key,
                "evidenceFingerprint": review.evidence_fingerprint,
                "disposition": match review.disposition {
                    Disposition::Expected => "expected",
                    Disposition::Anomalous => "anomalous",
                },
                "note": review.note,
                "reviewedAt": review.reviewed_at,
            })).collect::<Vec<_>>(),
            "entryPoints": without_nulls(json!(entries)),
            "namedViews": document.named_views.get(&id).cloned().unwrap_or_default(),
        });
        if self.stored.is_null() {
            record["createdAt"] = json!(self.created);
        }
        Some(record)
    }

    fn scope(&self, saved: &SavedWorkspace) -> Value {
        let stored = self.stored.get("scope").and_then(Value::as_object);
        let mut scope = stored.cloned().unwrap_or_else(|| {
            let mut scope = Map::new();
            scope.insert("layout".into(), json!("overview"));
            scope.insert("argoAppFilter".into(), json!(""));
            scope
        });
        // A stored kind also carries fields that do not identify it, such as short names.
        let stored_kinds = scope
            .get("kinds")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let kinds = saved.kinds.iter().map(|kind| {
            stored_kinds
                .iter()
                .find(|stored| kind_key(stored).as_deref() == Some(&kind.key()))
                .cloned()
                .unwrap_or_else(|| json!(kind))
        });
        scope.insert("kinds".into(), kinds.collect());
        scope.insert("clusterContext".into(), json!(saved.context));
        scope.insert("namespaces".into(), json!(saved.namespaces));
        if saved.group.is_empty() {
            scope.remove("clusterGroup");
        } else {
            let id = scope
                .get("clusterGroup")
                .and_then(|group| group.get("id"))
                .cloned()
                .unwrap_or_else(|| json!(format!("group:{}", self.account_id)));
            scope.insert(
                "clusterGroup".into(),
                json!({ "id": id, "name": saved.group_name, "members": saved.contexts() }),
            );
        }
        Value::Object(scope)
    }

    fn forwards(&self, document: &Document, saved: &SavedWorkspace, source: &str) -> Vec<Value> {
        let stored = self
            .stored
            .get("portForwards")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        let mut forwards = Vec::new();
        for forward in saved
            .contexts()
            .into_iter()
            .filter_map(|context| {
                document
                    .saved_forward_presets
                    .get(&preset_key(source, context, &saved.name))
            })
            .flatten()
        {
            // The web saves forwards to Services only.
            let Some(fresh) = self.forward(forward) else {
                continue;
            };
            let same = |stored: &&Value| {
                ["clusterContext", "namespace", "serviceName", "servicePort"]
                    .iter()
                    .all(|key| stored.get(key) == fresh.get(key))
                    && ["localPort", "label"].iter().all(|key| {
                        let empty = |value: &&Value| !value.is_null() && **value != json!("");
                        stored.get(key).filter(empty) == fresh.get(key).filter(empty)
                    })
            };
            forwards.push(stored.iter().find(same).cloned().unwrap_or(fresh));
        }
        forwards
    }

    fn forward(&self, forward: &SavedForward) -> Option<Value> {
        let request = &forward.request;
        let service = request.target_name.as_deref()?;
        if request.target_kind.as_deref() != Some("Service") {
            return None;
        }
        let id = format!(
            "{}/{}/{service}:{}:{}",
            request.cluster_context,
            request.namespace,
            request.remote_port,
            request.local_port.unwrap_or_default()
        );
        Some(without_nulls(json!({
            "id": id,
            "clusterContext": request.cluster_context,
            "namespace": request.namespace,
            "serviceName": service,
            "servicePort": request.remote_port,
            "localPort": request.local_port,
            "label": (!forward.label.is_empty()).then_some(&forward.label),
            "createdAt": self.created,
            "updatedAt": self.created,
        })))
    }
}

fn kind_key(stored: &Value) -> Option<String> {
    let mut stored = stored.clone();
    if let Some(kind) = stored.as_object_mut() {
        kind.remove("shortNames");
    }
    serde_json::from_value::<SavedKind>(stored)
        .ok()
        .map(|kind| kind.key())
}

/// The web leaves out fields without a value.
fn without_nulls(value: Value) -> Value {
    match value {
        Value::Object(fields) => fields
            .into_iter()
            .filter(|(_, value)| !value.is_null())
            .map(|(key, value)| (key, without_nulls(value)))
            .collect::<Map<_, _>>()
            .into(),
        Value::Array(items) => items.into_iter().map(without_nulls).collect(),
        value => value,
    }
}

#[cfg(test)]
#[path = "account_tests.rs"]
mod tests;
