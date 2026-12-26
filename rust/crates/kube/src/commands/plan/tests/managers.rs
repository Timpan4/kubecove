//! Field ownership as the API server keeps it, and the Plans that depend on it. A manager is its
//! name and operation. Lists count as one field.

use super::*;
use std::collections::BTreeSet;

type Path = Vec<String>;
type Owners = BTreeMap<(String, String), BTreeSet<Path>>;

/// How a request identifies itself.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Caller {
    manager: String,
    apply: bool,
    force: bool,
}

impl Caller {
    pub(super) fn of(request: &http::request::Parts) -> Self {
        let query = request.uri.query().unwrap_or_default();
        let manager = query
            .split('&')
            .find_map(|pair| pair.strip_prefix("fieldManager="));
        let content = request.headers.get(http::header::CONTENT_TYPE);
        Self {
            manager: manager.unwrap_or("unknown").to_owned(),
            apply: content.is_some_and(|value| value == "application/apply-patch+yaml"),
            force: query.contains("force=true"),
        }
    }

    /// The object after this request, or the conflicts that refuse it. `live` is null for a create.
    pub(super) fn save(&self, live: &Value, body: &Value) -> Result<Value, String> {
        let mut object = live.clone();
        merge(&mut object, body);
        let mut owners = decode(&live["metadata"]["managedFields"]);
        let operation = if self.apply { "Apply" } else { "Update" };
        let caller = (self.manager.clone(), operation.to_owned());
        if self.apply {
            let sent: BTreeSet<_> = leaves(body).into_keys().collect();
            let last = owners
                .insert(caller.clone(), sent.clone())
                .unwrap_or_default();
            for path in last.difference(&sent) {
                if !owners.values().any(|fields| fields.contains(path)) {
                    remove(&mut object, path);
                }
            }
        }
        let (before, after) = (leaves(live), leaves(&object));
        let changed: BTreeSet<_> = after
            .iter()
            .filter(|(path, value)| before.get(*path) != Some(*value))
            .map(|(path, _)| path.clone())
            .collect();
        let mut conflicts = Vec::new();
        for (owner, fields) in &mut owners {
            if *owner == caller {
                continue;
            }
            if self.apply && !self.force {
                for path in fields.intersection(&changed) {
                    conflicts.push(format!(
                        "conflict with \"{}\" using v1: .{}",
                        owner.0,
                        path.join(".")
                    ));
                }
            }
            fields.retain(|path| !changed.contains(path) && after.contains_key(path));
        }
        if !conflicts.is_empty() {
            return Err(conflicts.join("\n"));
        }
        if !self.apply {
            owners.entry(caller).or_default().extend(changed);
        }
        owners.retain(|_, fields| !fields.is_empty());
        object["metadata"]["managedFields"] = encode(&owners);
        Ok(object)
    }
}

pub(super) fn conflict(message: &str) -> Response<Body> {
    answer(
        409,
        &json!({"kind": "Status", "apiVersion": "v1", "status": "Failure", "code": 409,
            "reason": "Conflict", "message": message,
            "details": {"causes": [{"reason": "FieldManagerConflict", "message": message}]}}),
    )
}

pub(super) fn merge(target: &mut Value, patch: &Value) {
    let Some(fields) = patch.as_object() else {
        target.clone_from(patch);
        return;
    };
    if !target.is_object() {
        *target = json!({});
    }
    for (key, value) in fields {
        if value.is_null() {
            target.as_object_mut().unwrap().remove(key);
        } else {
            merge(&mut target[key], value);
        }
    }
}

/// Every field that can have an owner, with its value.
fn leaves(object: &Value) -> BTreeMap<Path, Value> {
    fn walk(value: &Value, path: &mut Path, found: &mut BTreeMap<Path, Value>) {
        match value.as_object() {
            Some(fields) if !fields.is_empty() => {
                for (key, value) in fields {
                    path.push(key.clone());
                    walk(value, path, found);
                    path.pop();
                }
            }
            _ => {
                found.insert(path.clone(), value.clone());
            }
        }
    }
    let mut found = BTreeMap::new();
    if object.is_object() {
        walk(object, &mut Vec::new(), &mut found);
    }
    found.retain(|path, _| match path[0].as_str() {
        "metadata" => ["labels", "annotations"].contains(&path[1].as_str()),
        "apiVersion" | "kind" => false,
        _ => true,
    });
    found
}

fn remove(object: &mut Value, path: &[String]) {
    let (last, parents) = path.split_last().unwrap();
    let mut node = object;
    for key in parents {
        node = &mut node[key];
    }
    node.as_object_mut().unwrap().remove(last);
}

fn encode(owners: &Owners) -> Value {
    let entry = |((manager, operation), fields): (&(String, String), &BTreeSet<Path>)| {
        let mut tree = json!({});
        for path in fields {
            let mut node = &mut tree;
            for key in path {
                node = &mut node[format!("f:{key}")];
            }
            *node = json!({});
        }
        json!({"manager": manager, "operation": operation, "apiVersion": "v1",
            "fieldsType": "FieldsV1", "fieldsV1": tree})
    };
    owners.iter().map(entry).collect()
}

fn decode(entries: &Value) -> Owners {
    fn walk(node: &Value, path: &mut Path, fields: &mut BTreeSet<Path>) {
        for (key, below) in node.as_object().unwrap() {
            path.push(key.strip_prefix("f:").unwrap().to_owned());
            if below.as_object().unwrap().is_empty() {
                fields.insert(path.clone());
            } else {
                walk(below, path, fields);
            }
            path.pop();
        }
    }
    let mut owners = Owners::new();
    for entry in entries.as_array().into_iter().flatten() {
        let text = |key: &str| entry[key].as_str().unwrap().to_owned();
        let fields = owners
            .entry((text("manager"), text("operation")))
            .or_default();
        walk(&entry["fieldsV1"], &mut Vec::new(), fields);
    }
    owners
}

fn with_data(data: &Value) -> Value {
    let mut object = config("a");
    object["data"] = data.clone();
    object
}

/// The object as `manager` leaves it with an ordinary create or patch.
fn updated_by(manager: &str, live: &Value, body: &Value) -> Value {
    let caller = Caller {
        manager: manager.into(),
        ..Caller::default()
    };
    caller.save(live, body).unwrap()
}

fn lab() -> Lab {
    Lab::new(&[object("Namespace", None, "shop")])
}

/// Reviews the manifest like the manifest source does: create it, or apply it to what is there.
async fn review(lab: &Lab, data: &Value) -> PlanPreview {
    let wanted = with_data(data);
    let mut desired = manifest("ConfigMap", Some("shop"), "a");
    desired.data = json!({"data": data});
    let mut reviewer = Box::pin(lab.begin(PlanKind::Manifests, PlanFailurePolicy::Stop)).await;
    let exists = lab.api().objects.contains_key(&path_of(&wanted));
    let resource = resource(&wanted);
    if exists {
        let live = lab.live(&wanted);
        Box::pin(reviewer.apply(&resource, &live, desired, meta(PlanOperation::Apply)))
            .await
            .unwrap();
    } else {
        Box::pin(reviewer.create(&resource, true, desired, meta(PlanOperation::Create)))
            .await
            .unwrap();
    }
    lab.complete(reviewer)
}

fn data(lab: &Lab) -> Value {
    lab.api().objects[&path_of(&config("a"))]["data"].clone()
}

#[tokio::test(start_paused = true)]
async fn an_object_that_a_plan_created_can_be_changed_again_and_again() {
    let lab = lab();
    for color in ["red", "green", "blue"] {
        let wanted = json!({"color": color, "size": "m"});
        let run = lab.run(&review(&lab, &wanted).await).await;
        assert_eq!(outcomes(&run), [Outcome::Applied], "{color}");
        assert_eq!(data(&lab), wanted);
    }
    let same = review(&lab, &json!({"color": "blue", "size": "m"})).await;
    assert_eq!(reviews_of(&same), [PlanItemReviewState::Unchanged]);

    // The first change took `color` over by force. The second one owned it.
    let sent = std::mem::take(&mut lab.api().patches);
    let live: Vec<_> = sent.iter().filter(|(dry_run, ..)| !dry_run).collect();
    assert_eq!(live.len(), 2);
    assert!(live[0].1.force && !live[1].1.force);
    // The dry runs of the review and of the run are the same request as the write.
    for (_, caller, body) in live {
        let same = |sent: &&(bool, Caller, Value)| sent.0 && sent.1 == *caller && sent.2 == *body;
        assert_eq!(sent.iter().filter(same).count(), 2);
    }
}

#[tokio::test(start_paused = true)]
async fn a_field_of_another_manager_blocks_the_item_and_is_never_taken() {
    let created = updated_by(
        "kubectl-create",
        &Value::Null,
        &with_data(&json!({"a": "1"})),
    );
    let shared = updated_by("kubecove", &created, &json!({"data": {"b": "1"}}));
    for (object, wanted) in [
        (&created, json!({"a": "2"})),
        // One conflict with KubeCove itself does not excuse the other one.
        (&shared, json!({"a": "2", "b": "2"})),
    ] {
        let lab = Lab::new(std::slice::from_ref(object));
        let preview = review(&lab, &wanted).await;
        assert_eq!(reviews_of(&preview), [PlanItemReviewState::Blocked]);
        let reason = preview.items[0].reason.as_deref().unwrap();
        assert!(reason.contains("kubectl-create"), "{reason}");
        assert_eq!(preview.review_id, None);
        assert_eq!(lab.api().writes, [] as [std::string::String; 0]);
    }

    let lab = Lab::new(std::slice::from_ref(&shared));
    let run = lab
        .run(&review(&lab, &json!({"a": "1", "b": "2"})).await)
        .await;
    assert_eq!(outcomes(&run), [Outcome::Applied]);
    let stored = lab.api().objects[&path_of(&shared)].clone();
    let owners = decode(&stored["metadata"]["managedFields"]);
    let kubectl = &owners[&("kubectl-create".to_owned(), "Update".to_owned())];
    assert!(kubectl.contains(&vec!["data".to_owned(), "a".to_owned()]));
}

#[tokio::test(start_paused = true)]
async fn a_field_that_left_the_manifest_is_named_because_it_stays() {
    let lab = lab();
    let both = json!({"color": "red", "size": "m"});
    lab.run(&review(&lab, &both).await).await;

    let preview = review(&lab, &json!({"color": "red"})).await;
    let item = &preview.items[0];
    assert_eq!(item.review, PlanItemReviewState::Unchanged);
    assert!(item.reason.as_deref().unwrap().contains("not in the file"));
    assert!(
        item.notices
            .iter()
            .any(|notice| notice.contains("data.size"))
    );
}

#[tokio::test(start_paused = true)]
async fn a_create_leaves_an_object_alone_that_appeared_after_the_review() {
    let lab = lab();
    let preview = review(&lab, &json!({"color": "red"})).await;
    let theirs = updated_by(
        "kubecove",
        &Value::Null,
        &with_data(&json!({"color": "blue"})),
    );
    let path = path_of(&theirs);
    lab.api().objects.insert(path, theirs);
    let run = lab.run(&preview).await;
    assert_eq!(outcomes(&run), [Outcome::Failed]);
    assert_eq!(lab.api().writes, [] as [std::string::String; 0]);
    assert_eq!(data(&lab), json!({"color": "blue"}));
}
