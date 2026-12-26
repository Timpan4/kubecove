//! The common choices of a definition as fields. The YAML stays the one source of the draft: a
//! field reads its value from the text and writes it back, so nothing without a field is lost.
//! `definition-form.ts` has the same fields.

use super::yaml_text::{self, Unreadable};
use kubecove_lib::models::{DefinitionIssue, DefinitionIssueSeverity, PlanInputFile};
use serde_json::{Value, json};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FieldType {
    Text,
    Duration,
    Check,
    /// On when the key exists, as in `syncPolicy.automated`.
    Present,
    Select(&'static [&'static str]),
}

#[derive(Clone, Copy)]
struct Spec {
    label: &'static str,
    path: &'static str,
    kind: FieldType,
    required: bool,
    /// Shown only while this key exists.
    when: Option<&'static str>,
}

struct Group {
    title: &'static str,
    fields: &'static [Spec],
}

const fn field(label: &'static str, path: &'static str, kind: FieldType) -> Spec {
    Spec {
        label,
        path,
        kind,
        required: false,
        when: None,
    }
}

const fn text(label: &'static str, path: &'static str) -> Spec {
    field(label, path, FieldType::Text)
}

const fn needed(label: &'static str, path: &'static str) -> Spec {
    Spec {
        required: true,
        ..field(label, path, FieldType::Text)
    }
}

const fn check(label: &'static str, path: &'static str) -> Spec {
    field(label, path, FieldType::Check)
}

const fn check_when(label: &'static str, path: &'static str, when: &'static str) -> Spec {
    Spec {
        when: Some(when),
        ..check(label, path)
    }
}

const INTERVAL: Spec = Spec {
    required: true,
    ..field("Interval", "spec.interval", FieldType::Duration)
};
const TIMEOUT: Spec = field("Timeout", "spec.timeout", FieldType::Duration);
const TARGET_NAMESPACE: Spec = text("Target namespace", "spec.targetNamespace");
const SERVICE_ACCOUNT: Spec = text("Service account", "spec.serviceAccountName");
const REPOSITORY: Spec = needed("Repository", "spec.url");
const SECRET: Spec = text("Existing Secret", "spec.secretRef.name");
const CHART_SOURCES: FieldType = FieldType::Select(&["HelmRepository", "GitRepository", "Bucket"]);
const KUSTOMIZE_SOURCES: FieldType =
    FieldType::Select(&["GitRepository", "OCIRepository", "Bucket"]);

const IDENTITY: Group = Group {
    title: "Definition",
    fields: &[
        needed("Name", "metadata.name"),
        needed("Namespace", "metadata.namespace"),
    ],
};

/// Keeps groups in static memory, which a call to a `const fn` alone does not.
macro_rules! fixed {
    ($groups:expr) => {{
        const GROUPS: &[Group] = $groups;
        GROUPS
    }};
}

/// The groups of an Application whose spec is at `$spec`.
macro_rules! application {
    ($spec:literal) => {
        fixed!(&[
            Group {
                title: "Source",
                fields: &[
                    needed("Project", concat!($spec, ".project")),
                    needed("Repository", concat!($spec, ".source.repoURL")),
                    text("Path", concat!($spec, ".source.path")),
                    text("Chart", concat!($spec, ".source.chart")),
                    text("Revision", concat!($spec, ".source.targetRevision")),
                ],
            },
            Group {
                title: "Destination",
                fields: &[
                    text("Cluster server", concat!($spec, ".destination.server")),
                    text("Cluster name", concat!($spec, ".destination.name")),
                    text(
                        "Destination namespace",
                        concat!($spec, ".destination.namespace"),
                    ),
                ],
            },
            Group {
                title: "Sync policy",
                fields: &[
                    field(
                        "Sync automatically",
                        concat!($spec, ".syncPolicy.automated"),
                        FieldType::Present,
                    ),
                    check_when(
                        "Prune removed resources",
                        concat!($spec, ".syncPolicy.automated.prune"),
                        concat!($spec, ".syncPolicy.automated"),
                    ),
                    check_when(
                        "Undo manual changes",
                        concat!($spec, ".syncPolicy.automated.selfHeal"),
                        concat!($spec, ".syncPolicy.automated"),
                    ),
                ],
            },
        ])
    };
}

macro_rules! group {
    ($title:literal: $($field:expr),+ $(,)?) => {
        Group {
            title: $title,
            fields: &[$($field),+],
        }
    };
}

fn groups(kind: &str) -> Option<&'static [Group]> {
    let groups = match kind {
        "Application" => application!("spec"),
        "ApplicationSet" => application!("spec.template.spec"),
        "AppProject" => fixed!(&[group!("Project": text("Description", "spec.description"))]),
        "GitRepository" => fixed!(&[group!("Source":
            REPOSITORY,
            text("Branch", "spec.ref.branch"),
            text("Tag", "spec.ref.tag"),
            SECRET,
            INTERVAL,
        )]),
        "OCIRepository" => fixed!(&[group!("Source":
            REPOSITORY,
            text("Tag", "spec.ref.tag"),
            text("Digest", "spec.ref.digest"),
            SECRET,
            INTERVAL,
        )]),
        "HelmRepository" => fixed!(&[group!("Source": REPOSITORY, SECRET, INTERVAL)]),
        "HelmChart" => fixed!(&[group!("Source":
            needed("Chart", "spec.chart"),
            text("Version", "spec.version"),
            field("Source kind", "spec.sourceRef.kind", CHART_SOURCES),
            needed("Source name", "spec.sourceRef.name"),
            INTERVAL,
        )]),
        "Bucket" => fixed!(&[group!("Source":
            needed("Endpoint", "spec.endpoint"),
            needed("Bucket", "spec.bucketName"),
            SECRET,
            INTERVAL,
        )]),
        "Kustomization" => fixed!(&[
            group!("Source":
                field("Source kind", "spec.sourceRef.kind", KUSTOMIZE_SOURCES),
                needed("Source name", "spec.sourceRef.name"),
                text("Path", "spec.path"),
            ),
            group!("Reconcile":
                INTERVAL,
                TIMEOUT,
                TARGET_NAMESPACE,
                SERVICE_ACCOUNT,
                check("Prune removed resources", "spec.prune"),
                check("Wait until healthy", "spec.wait"),
            ),
        ]),
        "HelmRelease" => fixed!(&[
            group!("Chart":
                text("Chart", "spec.chart.spec.chart"),
                text("Version", "spec.chart.spec.version"),
                field("Source kind", "spec.chart.spec.sourceRef.kind", CHART_SOURCES),
                text("Source name", "spec.chart.spec.sourceRef.name"),
            ),
            group!("Reconcile": INTERVAL, TIMEOUT, TARGET_NAMESPACE, SERVICE_ACCOUNT),
        ]),
        "ImageRepository" => {
            fixed!(&[group!("Source": needed("Image", "spec.image"), SECRET, INTERVAL)])
        }
        "ImagePolicy" => fixed!(&[group!("Policy":
            needed("Image repository", "spec.imageRepositoryRef.name"),
            text("Version range", "spec.policy.semver.range"),
        )]),
        "ImageUpdateAutomation" => fixed!(&[
            group!("Source": needed("Source name", "spec.sourceRef.name"), INTERVAL),
            group!("Update":
                text("Path to update", "spec.update.path"),
                text("Branch to read", "spec.git.checkout.ref.branch"),
                text("Branch to push", "spec.git.push.branch"),
            ),
        ]),
        "Alert" => fixed!(&[group!("Notification":
            needed("Provider", "spec.providerRef.name"),
            field("Severity", "spec.eventSeverity", FieldType::Select(&["info", "error"])),
        )]),
        "Provider" => fixed!(&[group!("Notification":
            needed("Type", "spec.type"),
            text("Channel", "spec.channel"),
            SECRET,
        )]),
        "Receiver" => fixed!(&[group!("Webhook":
            needed("Type", "spec.type"),
            needed("Existing Secret", "spec.secretRef.name"),
        )]),
        _ => return None,
    };
    Some(groups)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Field {
    /// The path as the backend names it in an issue.
    pub id: &'static str,
    pub label: &'static str,
    pub kind: FieldType,
    pub required: bool,
    pub value: String,
    pub checked: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Form {
    kind: String,
    namespace: String,
    name: String,
    pub groups: Vec<(&'static str, Vec<Field>)>,
    pub note: Option<&'static str>,
}

fn path(dotted: &str) -> Vec<&str> {
    dotted.split('.').collect()
}

fn at<'a>(document: &'a Value, dotted: &str) -> Option<&'a Value> {
    yaml_text::get(document, &path(dotted))
}

fn string_at(document: &Value, dotted: &str) -> String {
    match at(document, dotted) {
        Some(Value::String(text)) => text.clone(),
        Some(value @ (Value::Bool(_) | Value::Number(_))) => value.to_string(),
        _ => String::new(),
    }
}

impl Form {
    /// The fields of one file, or why it has none.
    pub(super) fn read(content: &str) -> Result<Self, String> {
        let document = yaml_text::parse(content).map_err(|unreadable| match unreadable {
            Unreadable::Empty => "This file has no definition.".to_owned(),
            Unreadable::SeveralDocuments => {
                "This file has several documents. Change them in the YAML.".to_owned()
            }
            Unreadable::Invalid(line) => {
                let place = line
                    .map(|line| format!(" at line {line}"))
                    .unwrap_or_default();
                format!("The YAML is not valid{place}. Fix it to use the fields.")
            }
        })?;
        let kind = string_at(&document, "kind");
        let Some(groups) = groups(&kind) else {
            let subject = if kind.is_empty() { "this file" } else { &kind };
            return Err(format!(
                "There are no fields for {subject}. Change it in the YAML."
            ));
        };
        let chart_ref = kind == "HelmRelease" && at(&document, "spec.chartRef").is_some();
        let several = ["spec.sources", "spec.template.spec.sources"]
            .into_iter()
            .any(|path| at(&document, path).is_some());
        let shown = |spec: &&Spec| {
            spec.when.is_none_or(|when| at(&document, when).is_some())
                && !(several && path(spec.path).contains(&"source"))
        };
        let groups = std::iter::once(&IDENTITY)
            .chain(groups)
            .filter(|group| !(chart_ref && group.title == "Chart"))
            .map(|group| {
                let fields = group
                    .fields
                    .iter()
                    .filter(shown)
                    .map(|spec| read_field(&document, spec))
                    .collect();
                (group.title, fields)
            })
            .collect();
        let note = if chart_ref {
            Some("This HelmRelease uses spec.chartRef. Change its chart in the YAML.")
        } else if several {
            Some("This definition has several sources. Change them in the YAML.")
        } else {
            None
        };
        Ok(Self {
            namespace: string_at(&document, "metadata.namespace"),
            name: string_at(&document, "metadata.name"),
            kind,
            groups,
            note,
        })
    }

    pub(super) fn fields(&self) -> impl Iterator<Item = &Field> {
        self.groups.iter().flat_map(|(_, fields)| fields)
    }

    /// The field an issue is about. An Application of an ApplicationSet comes from its template, so
    /// its issues belong to the template's fields.
    fn issue_field(&self, issue: &DefinitionIssue) -> Option<String> {
        let field = issue.field.as_deref()?;
        let Some(object) = &issue.object else {
            return Some(field.to_owned());
        };
        let own = object.kind == self.kind
            && object.name == self.name
            && object.namespace.as_deref().unwrap_or_default() == self.namespace;
        if own {
            return Some(field.to_owned());
        }
        let child = self.kind == "ApplicationSet"
            && object.kind == "Application"
            && field.starts_with("spec.");
        child.then(|| format!("spec.template.{field}"))
    }
}

fn read_field(document: &Value, spec: &Spec) -> Field {
    let value = at(document, spec.path);
    Field {
        id: spec.path,
        label: spec.label,
        kind: spec.kind,
        required: spec.required,
        value: string_at(document, spec.path),
        checked: match spec.kind {
            // `enabled: false` turns off a key that is there.
            FieldType::Present => {
                value.is_some_and(|value| value.get("enabled") != Some(&Value::Bool(false)))
            }
            _ => value == Some(&Value::Bool(true)),
        },
    }
}

/// Writes a text field. An empty one removes its key. `None` when the text has to be changed by
/// hand.
pub(super) fn write_text(content: &str, field: &str, value: &str) -> Option<String> {
    if value.is_empty() {
        yaml_text::remove(content, &path(field))
    } else {
        yaml_text::set(content, &path(field), &json!(value))
    }
}

pub(super) fn write_check(content: &str, field: &Field, on: bool) -> Option<String> {
    let path = path(field.id);
    if field.kind != FieldType::Present {
        return yaml_text::set(content, &path, &json!(on));
    }
    if !on {
        return yaml_text::remove(content, &path);
    }
    let document = yaml_text::parse(content).ok()?;
    let Some(present) = yaml_text::get(&document, &path) else {
        return yaml_text::set(content, &path, &json!({}));
    };
    let switch = [path.as_slice(), &["enabled"]].concat();
    if present.as_object().is_some_and(|keys| keys.len() > 1) {
        yaml_text::remove(content, &switch)
    } else {
        yaml_text::set(content, &switch, &json!(true))
    }
}

fn is_duration(value: &str) -> bool {
    let mut rest = value;
    while !rest.is_empty() {
        let digits =
            |text: &str| text.len() - text.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let whole = digits(rest);
        if whole == 0 {
            return false;
        }
        rest = &rest[whole..];
        if let Some(fraction) = rest.strip_prefix('.') {
            let part = digits(fraction);
            if part == 0 {
                return false;
            }
            rest = &fraction[part..];
        }
        let Some(after) = ["ms", "s", "m", "h"]
            .into_iter()
            .find_map(|unit| rest.strip_prefix(unit))
        else {
            return false;
        };
        rest = after;
    }
    !value.is_empty()
}

/// What can be said about a value without a cluster. The backend checks everything again.
pub(super) fn local_error(field: &Field) -> Option<&'static str> {
    let value = &field.value;
    if value.trim().is_empty() {
        let typed = matches!(field.kind, FieldType::Text | FieldType::Duration);
        return (field.required && typed).then_some("Enter a value.");
    }
    (field.kind == FieldType::Duration && !is_duration(value) && !value.contains('<'))
        .then_some("Use a duration such as 10m or 1h30m.")
}

/// The issues of a preview by field ID. `previewed` is the text they are about: a field that
/// changed since then has no issue until the next preview.
pub(super) fn field_issues(
    now: &Form,
    previewed: &str,
    issues: &[DefinitionIssue],
) -> HashMap<&'static str, DefinitionIssue> {
    let mut found = HashMap::new();
    let Ok(then) = Form::read(previewed) else {
        return found;
    };
    let before: HashMap<_, _> = then
        .fields()
        .map(|field| (field.id, &field.value))
        .collect();
    let places: Vec<_> = issues
        .iter()
        .filter_map(|issue| Some((then.issue_field(issue)?, issue)))
        .collect();
    for field in now.fields() {
        if before.get(field.id) != Some(&&field.value) {
            continue;
        }
        let issue = places
            .iter()
            .filter(|(place, _)| place == field.id)
            .map(|(_, issue)| *issue)
            // The first error, or else the first warning.
            .min_by_key(|issue| issue.severity != DefinitionIssueSeverity::Error);
        if let Some(issue) = issue {
            found.insert(field.id, issue.clone());
        }
    }
    found
}

/// `Kind namespace/name` of the first definition in the files that can be read.
pub(super) fn draft_title(files: impl IntoIterator<Item = PlanInputFile>) -> Option<String> {
    files.into_iter().find_map(|file| {
        let document = yaml_text::parse(&file.content).ok()?;
        let (kind, name) = (
            string_at(&document, "kind"),
            string_at(&document, "metadata.name"),
        );
        if kind.is_empty() || name.is_empty() {
            return None;
        }
        let namespace = string_at(&document, "metadata.namespace");
        Some(super::model::title(
            &kind,
            Some(namespace.as_str()).filter(|namespace| !namespace.is_empty()),
            &name,
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use kubecove_lib::models::PlanObjectRef;

    const SET: &str = r#"apiVersion: argoproj.io/v1alpha1
kind: ApplicationSet
metadata:
  name: tenants
  namespace: argocd
spec:
  template:
    spec:
      project: platform
      source:
        repoURL: https://git.example.test/tenants.git
        targetRevision: main
      destination:
        namespace: "{{tenant}}"
"#;

    fn value(form: &Form, id: &str) -> (String, bool) {
        let field = form.fields().find(|field| field.id == id).unwrap();
        (field.value.clone(), field.checked)
    }

    fn issue(kind: &str, name: &str, field: &str) -> DefinitionIssue {
        DefinitionIssue {
            severity: DefinitionIssueSeverity::Error,
            message: "Not allowed.".into(),
            object: Some(PlanObjectRef {
                api_version: "argoproj.io/v1alpha1".into(),
                kind: kind.into(),
                namespace: Some("argocd".into()),
                name: name.into(),
            }),
            field: Some(field.into()),
        }
    }

    // Failure modes: a policy error is missed because it names a generated Application, an old
    // error stays at a field that was fixed, and a field shows for YAML it cannot change.

    #[test]
    fn an_issue_of_a_generated_application_shows_at_the_template_field() {
        const FIELD: &str = "spec.template.spec.destination.namespace";
        let form = Form::read(SET).unwrap();
        let issues = [issue(
            "Application",
            "tenant-a",
            "spec.destination.namespace",
        )];
        assert!(field_issues(&form, SET, &issues).contains_key(FIELD));

        let edited = write_text(SET, FIELD, "tenants").unwrap();
        let form = Form::read(&edited).unwrap();
        assert!(field_issues(&form, SET, &issues).is_empty());

        let other = [issue("ApplicationSet", "other", FIELD)];
        assert!(field_issues(&form, &edited, &other).is_empty());
    }

    #[test]
    fn automatic_sync_brings_its_choices_and_takes_them_away() {
        const AUTOMATED: &str = "spec.template.spec.syncPolicy.automated";
        let toggle = |text: &str, id: &str, on: bool| {
            let form = Form::read(text).unwrap();
            let field = form.fields().find(|field| field.id == id).unwrap();
            write_check(text, field, on).unwrap()
        };
        let prune = format!("{AUTOMATED}.prune");
        assert!(
            Form::read(SET)
                .unwrap()
                .fields()
                .all(|field| field.id != prune)
        );
        let on = toggle(SET, AUTOMATED, true);
        assert!(value(&Form::read(&on).unwrap(), AUTOMATED).1);
        let pruned = toggle(&on, &prune, true);
        assert!(value(&Form::read(&pruned).unwrap(), &prune).1);
        assert_eq!(toggle(&pruned, AUTOMATED, false), SET);

        let disabled = pruned.replace("prune: true", "enabled: false");
        assert!(!value(&Form::read(&disabled).unwrap(), AUTOMATED).1);
        let enabled = toggle(&disabled, AUTOMATED, true);
        assert!(value(&Form::read(&enabled).unwrap(), AUTOMATED).1);
    }

    #[test]
    fn several_sources_have_no_source_fields() {
        let text = SET.replace("      source:\n", "      sources: []\n      source:\n");
        let form = Form::read(&text).unwrap();
        assert!(form.fields().all(|field| !field.id.contains(".source.")));
        assert!(form.note.is_some());
        assert_eq!(
            Form::read("kind: [\n")
                .unwrap_err()
                .split(" at line")
                .next(),
            Some("The YAML is not valid")
        );
    }

    #[test]
    fn durations_are_checked_and_placeholders_are_left_to_the_backend() {
        let field = |value: &str| Field {
            id: "spec.interval",
            label: "Interval",
            kind: FieldType::Duration,
            required: true,
            value: value.into(),
            checked: false,
        };
        for value in ["10m", "1h30m", "1.5s", "500ms", "<interval>"] {
            assert_eq!(local_error(&field(value)), None, "{value}");
        }
        for value in ["", "10", "m", "10 m", "1.s", "ten"] {
            assert!(local_error(&field(value)).is_some(), "{value}");
        }
    }
}
