//! The rows picked for one bulk action. A pick is one exact live object, its UID in one context, so
//! an object that replaced it is never acted on in its place.

use super::super::Page;
use crate::model::RowsId;
use kubecove_lib::models::{
    PlanObjectRef, PlanSelectedObject, ResourceActionKind, ResourceSummary,
};
use std::cell::Cell;
use std::collections::{HashMap, HashSet};

const NO_ACTION: &str = "No bulk action works for every picked object.";
const TWO_CONTEXTS: &str = "Pick objects of one context. A Plan runs in one context.";
/// The action, its button and the subject of its Plan.
type Offered = (ResourceActionKind, &'static str, &'static str);
/// An edit or a rollback needs input per object, so neither is here.
const ACTIONS: [Offered; 4] = [
    (ResourceActionKind::Restart, "Restart", "bulk restart"),
    (ResourceActionKind::Pause, "Pause rollout", "bulk pause"),
    (ResourceActionKind::Resume, "Resume rollout", "bulk resume"),
    (ResourceActionKind::Delete, "Delete", "bulk delete"),
];

/// What the table reads. Picks from another scope would act on rows the user left. A filter, a sort
/// and a page keep them.
#[derive(PartialEq)]
pub(super) struct Scope {
    pub epoch: u64,
    pub page: Page,
    pub contexts: Vec<String>,
    pub context_filter: Vec<String>,
    pub namespaces: Vec<String>,
    /// Kinds that discovery finds later join "all" without a change of scope.
    pub all_kinds: bool,
    pub kinds: Option<HashSet<String>>,
    pub custom_kind: Option<(String, String)>,
    pub application: Option<(Option<String>, String)>,
}

pub(super) struct Picked {
    /// Its place among all picks.
    order: u64,
    target: PlanSelectedObject,
    actions: Vec<ResourceActionKind>,
}

/// The rows that match the scope and the filters, on all pages.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Matching {
    pub inputs: (RowsId, u64, u64, u64),
    /// Those with a UID.
    pub pickable: usize,
    pub all_picked: bool,
}

#[derive(Default)]
pub(super) struct BulkSelection {
    pub scope: Option<Scope>,
    /// By context, then by UID. A context without a pick is not here.
    picks: HashMap<String, HashMap<String, Picked>>,
    /// The context and UID of the row that a range starts at.
    pub anchor: Option<(String, String)>,
    /// The rows that the picks were last compared with.
    pub checked: Option<(RowsId, u64)>,
    pub matching: Cell<Option<Matching>>,
    next: u64,
    revision: u64,
}

pub(super) fn uid(row: &ResourceSummary) -> Option<&str> {
    row.uid.as_deref().filter(|uid| !uid.is_empty())
}

fn actions(row: &ResourceSummary) -> Vec<ResourceActionKind> {
    let supported: Vec<_> = crate::actions::rows(row)
        .into_iter()
        .map(|own| own.action)
        .collect();
    ACTIONS
        .iter()
        .map(|(action, ..)| *action)
        .filter(|action| match action {
            // One row offers both, by what the Deployment does now. The review tells them apart.
            ResourceActionKind::Resume => supported.contains(&ResourceActionKind::Pause),
            action => supported.contains(action),
        })
        .collect()
}

fn target(row: &ResourceSummary, uid: &str) -> PlanSelectedObject {
    // Listed built-in rows can omit their version.
    let api_version = row.api_version.clone().unwrap_or_else(|| {
        match row.kind.as_str() {
            "Deployment" | "StatefulSet" | "DaemonSet" => "apps/v1",
            _ => "v1",
        }
        .to_owned()
    });
    PlanSelectedObject {
        object: PlanObjectRef {
            api_version,
            kind: row.kind.clone(),
            namespace: row.namespace.clone().filter(|name| !name.is_empty()),
            name: row.name.clone(),
        },
        uid: uid.to_owned(),
    }
}

impl BulkSelection {
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn len(&self) -> usize {
        self.picks.values().map(HashMap::len).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.picks.is_empty()
    }

    pub fn contains(&self, row: &ResourceSummary) -> bool {
        uid(row).is_some_and(|uid| {
            (self.picks.get(&row.cluster)).is_some_and(|picks| picks.contains_key(uid))
        })
    }

    /// The context of the picks, when they share one.
    pub fn context(&self) -> Option<&str> {
        let mut contexts = self.picks.keys();
        contexts
            .next()
            .filter(|_| self.picks.len() == 1)
            .map(String::as_str)
    }

    /// Picks the row or leaves it out. A row without a UID stays out.
    pub fn set(&mut self, row: &ResourceSummary, picked: bool) {
        let Some(uid) = uid(row) else {
            return;
        };
        if self.contains(row) == picked {
            return;
        }
        self.revision += 1;
        if picked {
            self.next += 1;
            let pick = Picked {
                order: self.next,
                target: target(row, uid),
                actions: actions(row),
            };
            let picks = self.picks.entry(row.cluster.clone()).or_default();
            picks.insert(uid.to_owned(), pick);
        } else if let Some(picks) = self.picks.get_mut(&row.cluster) {
            picks.remove(uid);
            if picks.is_empty() {
                self.picks.remove(&row.cluster);
            }
        }
    }

    pub fn clear(&mut self) {
        *self = Self {
            revision: self.revision + 1,
            ..Self::default()
        };
    }

    /// Drops the objects that are not in `rows` any more. One that was replaced under the same name
    /// has another UID, so it goes too.
    pub fn retain(&mut self, rows: &[ResourceSummary]) {
        let live: HashSet<(&str, &str)> = rows
            .iter()
            .filter_map(|row| Some((row.cluster.as_str(), uid(row)?)))
            .collect();
        let before = self.len();
        self.picks.retain(|context, picks| {
            picks.retain(|uid, _| live.contains(&(context.as_str(), uid.as_str())));
            !picks.is_empty()
        });
        if self.len() != before {
            self.revision += 1;
        }
    }

    /// The actions that every picked object has, or why there is none.
    pub fn offers(&self) -> Result<Vec<Offered>, &'static str> {
        if self.picks.len() > 1 {
            return Err(TWO_CONTEXTS);
        }
        let offered: Vec<_> = ACTIONS
            .into_iter()
            .filter(|(action, ..)| {
                (self.picks.values().flat_map(HashMap::values))
                    .all(|pick| pick.actions.contains(action))
            })
            .collect();
        if offered.is_empty() {
            Err(NO_ACTION)
        } else {
            Ok(offered)
        }
    }

    /// The picked objects of `context` in the order of `listed`, then those the table does not list
    /// now, in the order they were picked.
    pub fn targets<'a>(
        &self,
        context: &str,
        listed: impl Iterator<Item = &'a ResourceSummary>,
    ) -> Vec<PlanSelectedObject> {
        let Some(picks) = self.picks.get(context) else {
            return Vec::new();
        };
        let mut left: HashMap<&str, &Picked> = picks
            .iter()
            .map(|(uid, pick)| (uid.as_str(), pick))
            .collect();
        let mut targets = Vec::with_capacity(left.len());
        for row in listed.filter(|row| row.cluster == context) {
            if let Some(pick) = uid(row).and_then(|uid| left.remove(uid)) {
                targets.push(pick.target.clone());
            }
        }
        let mut hidden: Vec<_> = left.into_values().collect();
        hidden.sort_unstable_by_key(|pick| pick.order);
        targets.extend(hidden.into_iter().map(|pick| pick.target.clone()));
        targets
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(kind: &str, name: &str, context: &str) -> ResourceSummary {
        serde_json::from_value(json!({
            "kind": kind, "cluster": context, "name": name, "namespace": "web", "age": "1d",
            "uid": format!("uid-{name}"),
        }))
        .unwrap()
    }

    fn names(bulk: &BulkSelection) -> Vec<&'static str> {
        (bulk.offers().unwrap_or_default().into_iter())
            .map(|(_, label, _)| label)
            .collect()
    }

    #[test]
    fn a_replaced_object_is_not_the_picked_one() {
        let mut bulk = BulkSelection::default();
        let (api, web) = (row("Deployment", "api", "dev"), row("Pod", "web", "dev"));
        bulk.set(&api, true);
        bulk.set(&web, true);
        let mut replaced = row("Deployment", "api", "dev").into_fields();
        replaced.uid = Some("uid-new".into());
        let replaced: ResourceSummary = replaced.into();
        assert!(!bulk.contains(&replaced));
        bulk.retain(&[replaced, web]);
        assert_eq!(bulk.len(), 1);
        // The same UID through another context is another object.
        assert!(!bulk.contains(&row("Pod", "web", "prod")));
    }

    #[test]
    fn a_plan_takes_one_context_and_an_action_that_all_objects_have() {
        let mut bulk = BulkSelection::default();
        bulk.set(&row("Deployment", "api", "dev"), true);
        assert_eq!(
            names(&bulk),
            ["Restart", "Pause rollout", "Resume rollout", "Delete"]
        );
        bulk.set(&row("Pod", "job", "dev"), true);
        assert_eq!(names(&bulk), ["Delete"]);
        let elsewhere = row("Pod", "job", "prod");
        bulk.set(&elsewhere, true);
        assert_eq!(bulk.offers(), Err(TWO_CONTEXTS));
        bulk.set(&elsewhere, false);
        bulk.set(&row("Node", "worker", "dev"), true);
        assert_eq!(bulk.offers(), Err(NO_ACTION));
    }

    #[test]
    fn a_picked_object_that_a_filter_hides_is_still_sent_to_the_review() {
        let mut bulk = BulkSelection::default();
        let (api, web) = (row("Deployment", "api", "dev"), row("Pod", "web", "dev"));
        bulk.set(&row("Pod", "last", "dev"), true);
        bulk.set(&api, true);
        bulk.set(&web, true);
        let targets: Vec<_> = (bulk.targets("dev", [&web].into_iter()).into_iter())
            .map(|target| (target.object.api_version, target.object.name))
            .collect();
        assert_eq!(
            targets,
            [
                ("v1".into(), "web".into()),
                ("v1".into(), "last".into()),
                ("apps/v1".into(), "api".into())
            ]
        );
    }
}
