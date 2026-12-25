//! Workspaces that the server keeps for the signed-in person (ADR 0056), as the web client's
//! `SavedWorkspace` JSON. The desktop shows a part of that JSON. A [`Link`] projects what it
//! shows before and after a change, so the server's merge keeps every field it never touched.

use super::{SavedKind, SavedWorkspace, shortcuts};
use crate::preferences::{Document, SavedForward, parse_web_workspace};
use crate::rbac::review::Disposition;
use kubecove_lib::models::MyWorkspaceUpdate;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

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
    /// Stored list items that this desktop refuses to show. A change to their list keeps them.
    hidden: BTreeMap<&'static str, Vec<Value>>,
    /// A change whose answer was lost. The server may have it, so it goes again before others.
    pub unanswered: Option<Sent>,
}

/// A change on its way to the server, and all that the desktop showed when it left.
#[derive(Clone, Debug)]
pub struct Sent {
    pub update: MyWorkspaceUpdate,
    shown: Value,
}

impl Link {
    pub fn new(account_id: String, created: String) -> Self {
        Self {
            account_id,
            stored: Value::Null,
            base: None,
            created,
            hidden: BTreeMap::new(),
            unanswered: None,
        }
    }

    /// Takes `stored` as the state both sides share, after [`adopt`] applied it.
    pub fn settle(&mut self, stored: Value, document: &Document, id: u64, source: &str) {
        self.stored = stored;
        self.hidden.clear();
        let shown = self.project(document, id, source).unwrap_or_default();
        for (field, identity) in [
            ("portForwards", &["id"][..]),
            ("rbacReviews", &["clusterContext", "objectKey"][..]),
        ] {
            let items = |value: &Value| value[field].as_array().cloned().unwrap_or_default();
            let known = items(&shown);
            let hidden = items(&self.stored)
                .into_iter()
                .filter(|item| {
                    !known
                        .iter()
                        .any(|known| identity.iter().all(|key| known.get(key) == item.get(key)))
                })
                .collect();
            self.hidden.insert(field, hidden);
        }
        self.base = self.project(document, id, source);
    }

    /// The server has `sent`, but the desktop has moved on. The next change starts from there.
    pub fn sent(&mut self, sent: &Sent) {
        if self.stored.is_null() {
            self.stored = json!({});
        }
        for (field, value) in sent.update.document.as_object().into_iter().flatten() {
            self.stored[field] = value.clone();
        }
        self.base = Some(sent.shown.clone());
    }

    /// Computes the shared state again after the desktop's shared port forwards changed.
    pub fn rebase(&mut self, document: &Document, id: u64, source: &str) {
        self.base = self.project(document, id, source);
    }

    /// The changes the server does not have, in order, when `sending` is already on its way.
    pub fn unsaved(
        &self,
        sending: Option<&Sent>,
        document: &Document,
        id: u64,
        source: &str,
        now: &str,
    ) -> Vec<Sent> {
        let mut link = self.clone();
        let again = link.unanswered.take().filter(|_| sending.is_none());
        if let Some(sent) = sending.or(again.as_ref()) {
            link.sent(sent);
        }
        let next = link.change(document, id, source, now);
        again.into_iter().chain(next).collect()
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
    pub fn sends_other_scope(&self, sent: &Sent, stored: &Value) -> bool {
        let scope = |value: &Value| value.get("scope").cloned();
        scope(&sent.update.document).or_else(|| scope(&self.stored)) != scope(stored)
    }

    pub fn is_stored(&self) -> bool {
        self.base.is_some()
    }

    /// Whether the desktop shows exactly what it showed when `sent` left.
    pub fn still_shows(&self, sent: &Sent, document: &Document, id: u64, source: &str) -> bool {
        self.project(document, id, source).as_ref() == Some(&sent.shown)
    }

    /// The unsaved change, or `None` when the server has what the desktop shows.
    ///
    /// It carries only the changed fields, and starts from their stored values. The desktop
    /// shows some of them in another form, which the server would take for another change.
    pub fn change(&self, document: &Document, id: u64, source: &str, now: &str) -> Option<Sent> {
        let shown = self.project(document, id, source)?;
        let Some(base) = &self.base else {
            let mut document = shown.clone();
            document["updatedAt"] = json!(now);
            let update = MyWorkspaceUpdate {
                id: self.account_id.clone(),
                base: None,
                document,
            };
            return Some(Sent { update, shown });
        };
        let changed = shown
            .as_object()?
            .iter()
            .filter(|(field, value)| base.get(field) != Some(value))
            .collect::<Vec<_>>();
        if changed.is_empty() {
            return None;
        }
        let mut from = Map::new();
        for field in ["id", "name", "updatedAt"] {
            if let Some(value) = self.stored.get(field) {
                from.insert(field.into(), value.clone());
            }
        }
        let mut mine = from.clone();
        for (field, value) in changed {
            let mut value = value.clone();
            if let Some(stored) = self.stored.get(field) {
                from.insert(field.clone(), stored.clone());
                // The server merges the pinned and recent items one by one.
                if let ("entryPoints", Some(stored), Some(shown)) =
                    (field.as_str(), stored.as_object(), value.as_object())
                {
                    let mut entries = stored.clone();
                    for (list, items) in shown {
                        if base["entryPoints"].get(list) != Some(items) {
                            entries.insert(list.clone(), items.clone());
                        }
                    }
                    value = Value::Object(entries);
                }
            }
            mine.insert(field.clone(), value);
        }
        mine.insert("updatedAt".into(), json!(now));
        let update = MyWorkspaceUpdate {
            id: self.account_id.clone(),
            base: Some(Value::Object(from)),
            document: Value::Object(mine),
        };
        Some(Sent { update, shown })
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
        for (field, hidden) in &self.hidden {
            if let Some(items) = record[*field].as_array_mut() {
                items.extend(hidden.iter().cloned());
            }
        }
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
