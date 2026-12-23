//! Saved resource browser questions, as `src/lib/named-views.ts` keeps them.
//! A view holds the filters and the explicit scope, never cluster objects:
//! opening one reads the cluster again.

use super::SavedKind;
use crate::model::BUILTIN_KINDS;
use crate::table_sort::{Column, Sort};
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// `RESOURCE_HEALTH_FILTERS`.
const HEALTH_FILTERS: [&str; 7] = [
    "all",
    "healthy",
    "attention",
    "degraded",
    "unknown",
    "notEvaluated",
    "restarted",
];
const NAME_LIMIT: usize = 80;

/// What a view asks: its filters and its scope.
#[derive(Clone, Debug, PartialEq)]
pub struct Question {
    pub search: String,
    pub kinds: Vec<SavedKind>,
    pub sort: Sort,
    /// One of `HEALTH_FILTERS`.
    pub health: String,
    pub git_ops_owner: Option<String>,
    pub contexts: Vec<String>,
    /// `None` only in a view saved with every namespace. The listed ones are never empty.
    pub namespaces: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NamedView {
    pub id: String,
    pub name: String,
    pub question: Question,
}

fn text_list(value: &Value) -> Option<Vec<String>> {
    value
        .as_array()?
        .iter()
        .map(|item| {
            item.as_str()
                .filter(|text| !text.is_empty())
                .map(str::to_owned)
        })
        .collect()
}

fn parse_kind(value: &Value) -> Option<SavedKind> {
    let mut value = value.clone();
    if let Some(api) = value.as_object_mut() {
        // The web stores a kind's aliases with it. They do not identify the kind.
        api.remove("shortNames");
    }
    match serde_json::from_value(value).ok()? {
        SavedKind::Name(name) if !BUILTIN_KINDS.contains(&name.as_str()) => None,
        SavedKind::Api(api)
            if [&api.version, &api.api_version, &api.kind, &api.plural]
                .into_iter()
                .any(String::is_empty) =>
        {
            None
        }
        kind => Some(kind),
    }
}

impl NamedView {
    /// `None` for anything this version cannot open exactly as it was saved.
    pub fn parse(value: &Value) -> Option<Self> {
        let text = |key: &str| value.get(key)?.as_str().map(str::to_owned);
        let id = text("id").filter(|id| !id.is_empty())?;
        let name = text("name").filter(|name| !name.trim().is_empty())?;
        let health = text("health").filter(|health| HEALTH_FILTERS.contains(&health.as_str()))?;
        let sort = value.get("sort")?;
        let column = Column::parse(sort.get("column")?.as_str()?)?;
        let kinds: Vec<_> = value
            .get("kinds")?
            .as_array()?
            .iter()
            .map(parse_kind)
            .collect::<Option<_>>()?;
        let contexts = text_list(value.get("contexts")?)?;
        let listed = text_list(value.get("namespaces")?)?;
        let namespaces = match (value.get("allNamespaces")?.as_bool()?, listed.is_empty()) {
            (true, true) => None,
            (false, false) => Some(listed),
            // Either every namespace, or the listed ones. Anything else is ambiguous.
            _ => return None,
        };
        let git_ops_owner = match value.get("gitOpsOwner")? {
            Value::Null => None,
            Value::String(owner) => Some(owner.clone()),
            _ => return None,
        };
        if kinds.is_empty() || contexts.is_empty() {
            return None;
        }
        Some(Self {
            id,
            name,
            question: Question {
                search: text("search")?,
                kinds,
                sort: Sort {
                    column,
                    desc: sort.get("desc")?.as_bool()?,
                },
                health,
                git_ops_owner,
                contexts,
                namespaces,
            },
        })
    }

    pub fn store(&self) -> Value {
        let Question {
            search,
            kinds,
            sort,
            health,
            git_ops_owner,
            contexts,
            namespaces,
        } = &self.question;
        json!({
            "id": self.id,
            "name": self.name.trim(),
            "search": search,
            "kinds": kinds,
            "sort": { "column": sort.column.stored(), "desc": sort.desc },
            "health": health,
            "gitOpsOwner": git_ops_owner,
            "contexts": contexts,
            "allNamespaces": namespaces.is_none(),
            "namespaces": namespaces.as_deref().unwrap_or_default(),
        })
    }

    /// Whether `name` is this view's whole name, in any case.
    pub fn is_named(&self, name: &str) -> bool {
        self.name.trim().to_lowercase() == name.trim().to_lowercase()
    }

    /// The view's contexts that the workspace still has, and the ones it lost.
    pub fn contexts(&self, workspace: &[String]) -> (Vec<String>, Vec<String>) {
        self.question
            .contexts
            .iter()
            .cloned()
            .partition(|context| workspace.contains(context))
    }
}

/// The views this version can open, and how many stored entries it cannot.
/// Those stay stored as they are. An ID stands for the first entry with it
/// that this version can open, so any other entry with that ID is one of them.
pub fn read(stored: &[Value]) -> (Vec<NamedView>, usize) {
    let mut views: Vec<NamedView> = Vec::with_capacity(stored.len());
    for view in stored.iter().filter_map(NamedView::parse) {
        if views.iter().all(|known| known.id != view.id) {
            views.push(view);
        }
    }
    let unsupported = stored.len() - views.len();
    (views, unsupported)
}

/// The reason a name cannot be used.
pub fn name_error(name: &str, views: &[NamedView], own_id: Option<&str>) -> Option<String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Some("Enter a name.".into());
    }
    if trimmed.chars().count() > NAME_LIMIT {
        return Some(format!("Use at most {NAME_LIMIT} characters."));
    }
    views
        .iter()
        .any(|view| own_id != Some(view.id.as_str()) && view.is_named(trimmed))
        .then(|| format!("A view named \"{trimmed}\" already exists."))
}

/// The entry that `read` shows for `id`.
fn position(stored: &[Value], id: &str) -> Option<usize> {
    stored
        .iter()
        .position(|entry| NamedView::parse(entry).is_some_and(|view| view.id == id))
}

/// Renames in place, so fields this version does not know stay.
pub fn rename(stored: &mut [Value], id: &str, name: &str) {
    if let Some(position) = position(stored, id) {
        stored[position]["name"] = name.trim().into();
    }
}

pub fn delete(stored: &mut Vec<Value>, id: &str) {
    if let Some(position) = position(stored, id) {
        stored.remove(position);
    }
}

fn listed<'a>(names: impl ExactSizeIterator<Item = &'a str>) -> String {
    let rest = names.len().saturating_sub(3);
    let first = names.take(3).collect::<Vec<_>>().join(", ");
    if rest > 0 {
        format!("{first} +{rest}")
    } else {
        first
    }
}

fn same_names<'a>(
    left: impl IntoIterator<Item = &'a String>,
    right: impl IntoIterator<Item = &'a String>,
) -> bool {
    left.into_iter().collect::<BTreeSet<_>>() == right.into_iter().collect::<BTreeSet<_>>()
}

impl Question {
    /// Whether `shown`, the browser's question, asks something else than this
    /// saved one. A context the workspace lost and the workspace's own
    /// namespace `limits` are not a change: the view's notices name them.
    /// `sort_lost` says that no row has the saved sort column.
    pub fn changed(
        &self,
        shown: &Self,
        workspace: &[String],
        limits: &[String],
        sort_lost: bool,
    ) -> bool {
        let kinds = |question: &Self| {
            question
                .kinds
                .iter()
                .map(SavedKind::key)
                .collect::<BTreeSet<_>>()
        };
        shown.search.trim() != self.search.trim()
            || shown.health != self.health
            || shown.git_ops_owner != self.git_ops_owner
            || (shown.sort != self.sort && !(sort_lost && shown.sort == Sort::default()))
            || !same_names(
                &shown.contexts,
                self.contexts
                    .iter()
                    .filter(|context| workspace.contains(context)),
            )
            || !same_names(
                shown.namespaces.iter().flatten(),
                self.namespaces.as_deref().unwrap_or(limits),
            )
            || kinds(shown) != kinds(self)
    }

    /// The scope in one line: contexts, namespaces, kinds and search.
    pub fn summary(&self) -> String {
        let mut parts = vec![
            listed(self.contexts.iter().map(String::as_str)),
            self.namespaces.as_ref().map_or_else(
                || "All namespaces".into(),
                |names| listed(names.iter().map(String::as_str)),
            ),
            listed(self.kinds.iter().map(SavedKind::label)),
        ];
        if !self.search.trim().is_empty() {
            parts.push(self.search.trim().to_owned());
        }
        parts.join(" · ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view() -> Value {
        json!({
            "id": "one", "name": "Restarts", "search": "restarts>=3",
            "kinds": ["Pod", "Node", {
                "group": "example.test", "version": "v1", "apiVersion": "example.test/v1",
                "kind": "Widget", "plural": "widgets", "namespaced": true,
            }],
            "sort": { "column": "age", "desc": true }, "health": "restarted", "gitOpsOwner": null,
            "contexts": ["prod"], "allNamespaces": false, "namespaces": ["payments"],
        })
    }

    fn changed(key: &str, value: Value) -> Value {
        let mut view = view();
        view[key] = value;
        view
    }

    #[test]
    fn a_view_reads_back_exactly_what_was_saved() {
        let stored = view();
        let parsed = NamedView::parse(&stored).expect("view");
        assert_eq!(parsed.store(), stored);
        assert_eq!(
            parsed.question.summary(),
            "prod · payments · Pod, Node, Widget · restarts>=3"
        );
        // The longest name the backend keeps.
        let longest = format!("printer:boolean:{}…", "🧭".repeat(64));
        for column in [
            "printer:integer:Replicas",
            "printer:date:Not after: UTC",
            &longest,
        ] {
            let declared = changed("sort", json!({ "column": column, "desc": true }));
            let parsed = NamedView::parse(&declared).expect("view");
            assert_eq!(parsed.store(), declared);
        }
        let mut all = changed("allNamespaces", json!(true));
        all["namespaces"] = json!([]);
        assert_eq!(
            NamedView::parse(&all).expect("view").question.namespaces,
            None
        );
    }

    #[test]
    fn an_entry_that_would_open_on_another_scope_is_not_opened() {
        for broken in [
            changed("namespaces", json!([])),
            changed("allNamespaces", json!(true)),
            changed("allNamespaces", Value::Null),
            changed("namespaces", json!(["a", 1])),
            changed("contexts", json!([])),
            changed("kinds", json!([])),
            changed("kinds", json!(["Pod", "Gone"])),
            changed("health", json!("new")),
            changed("sort", json!({ "column": "new", "desc": false })),
            changed(
                "sort",
                json!({ "column": "printer:integer:", "desc": false }),
            ),
            changed(
                "sort",
                json!({ "column": "printer:list:Size", "desc": false }),
            ),
        ] {
            assert_eq!(NamedView::parse(&broken), None, "{broken}");
        }
    }

    #[test]
    fn entries_and_fields_of_a_newer_version_survive_a_rename_and_a_delete() {
        let future = json!({ "id": "two", "name": "Later", "layout": "board" });
        let mut stored = vec![future.clone(), changed("colour", json!("red"))];
        assert_eq!(read(&stored).1, 1);
        rename(&mut stored, "one", " Crash loops ");
        assert_eq!(stored[1]["name"], "Crash loops");
        assert_eq!(stored[1]["colour"], "red");
        delete(&mut stored, "one");
        assert_eq!(stored, [future]);
    }

    #[test]
    fn a_change_never_reaches_another_entry_with_the_same_id() {
        let future = json!({ "id": "one", "name": "Later", "layout": "board" });
        let twin = changed("name", json!("Twin"));
        let mut stored = vec![future.clone(), view(), twin.clone()];
        let (views, unsupported) = read(&stored);
        assert_eq!((views.len(), unsupported), (1, 2));
        assert_eq!(views[0].name, "Restarts");
        rename(&mut stored, "one", "Crash loops");
        assert_eq!(stored[1]["name"], "Crash loops");
        assert_eq!((&stored[0], &stored[2]), (&future, &twin));
        delete(&mut stored, "one");
        assert_eq!(stored, [future, twin]);
    }

    #[test]
    fn a_custom_kind_saved_by_the_web_opens() {
        let mut web = view();
        web["kinds"][2]["shortNames"] = json!(["wd"]);
        let opened = NamedView::parse(&web).expect("view");
        assert_eq!(opened, NamedView::parse(&view()).expect("view"));
        web["kinds"][2]["scale"] = json!(true);
        assert_eq!(NamedView::parse(&web), None);
    }

    #[test]
    fn only_the_users_own_edits_change_an_opened_view() {
        let saved = NamedView::parse(&changed("contexts", json!(["prod", "gone"])))
            .expect("view")
            .question;
        let workspace = ["prod".to_owned(), "staging".to_owned()];
        let edited = |edit: &dyn Fn(&mut Question)| {
            let mut shown = saved.clone();
            // The browser shows only what the workspace still has.
            shown.contexts = vec!["prod".into()];
            edit(&mut shown);
            saved.changed(&shown, &workspace, &[], false)
        };
        assert!(!edited(&|_| {}));
        assert!(!edited(&|shown| shown.kinds.reverse()));
        assert!(edited(&|shown| shown.search.clear()));
        assert!(edited(&|shown| {
            shown.kinds.pop();
        }));
        assert!(edited(&|shown| shown.sort = Sort::default()));
        assert!(edited(&|shown| shown.health = "all".into()));
        assert!(edited(&|shown| shown.git_ops_owner = Some("app".into())));
        assert!(edited(&|shown| shown.contexts.push("staging".into())));
        assert!(edited(&|shown| shown.namespaces = None));

        let fell_back = Question {
            sort: Sort::default(),
            contexts: vec!["prod".into()],
            ..saved.clone()
        };
        assert!(!saved.changed(&fell_back, &workspace, &[], true));
        let all = Question {
            namespaces: None,
            ..saved.clone()
        };
        let limits = ["operations".to_owned()];
        let limited = Question {
            namespaces: Some(limits.to_vec()),
            contexts: vec!["prod".into()],
            ..saved.clone()
        };
        assert!(!all.changed(&limited, &workspace, &limits, false));
        assert!(all.changed(&limited, &workspace, &[], false));
    }

    #[test]
    fn names_are_unique_short_and_not_blank() {
        let padded = changed("name", json!(" Restarts "));
        let views = [NamedView::parse(&padded).expect("view")];
        assert!(views[0].is_named(" RESTARTS "));
        assert!(!views[0].is_named("restart"));
        assert!(!views[0].is_named(""));
        let error = |name: &str, own| name_error(name, &views, own);
        assert_eq!(error("  ", None).as_deref(), Some("Enter a name."));
        assert_eq!(
            error("restarts", None).as_deref(),
            Some("A view named \"restarts\" already exists.")
        );
        assert_eq!(error("RESTARTS", Some("one")), None);
        assert_eq!(
            error(&"x".repeat(81), None).as_deref(),
            Some("Use at most 80 characters.")
        );
    }
}
