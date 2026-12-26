//! The pinned inputs of a comparison, and what is missing from them. Nothing is rendered here, so
//! no delivered object ever gets an exact patch.
use super::super::{Reach, Subject, error_at, fact, plan_ref, warning};
use super::catalogue::Catalogue;
use super::impact::{inline_variables, names, overlay_siblings, path};
use super::links::{self, Link, Role};
use super::lookups::{Lookup, Lookups};
use super::{Key, joined, set, text};
use crate::models::{
    DefinitionBasis, DefinitionDifference, DefinitionPartial, DefinitionPartialKind, PlanObjectRef,
};
use kube::api::DynamicObject;
use serde_json::Value;
use std::collections::BTreeSet;

pub(super) struct Inputs<'a> {
    pub(super) catalogue: &'a Catalogue,
    pub(super) lookups: &'a Lookups,
    /// Sources whose artifact is still that of the old definition.
    pub(super) stale: &'a BTreeSet<Key>,
}

impl Inputs<'_> {
    /// Checks every name in a draft. A missing object is an error, an unreadable one is not.
    pub(super) fn references(
        &self,
        own: &PlanObjectRef,
        object: &DynamicObject,
        reach: &mut Reach,
    ) {
        for link in links::of(object) {
            let named = link.target.title();
            if own.namespace.as_deref() != Some(link.target.namespace.as_str()) {
                reach.issues.push(warning(
                    own,
                    &link.field,
                    "Flux can be set to refuse references to another namespace.".into(),
                ));
            }
            match link.role {
                Role::Content | Role::Dependency | Role::Uses => {
                    let kind = link.target.kind.as_str();
                    if self.catalogue.get(&link.target).is_none() && self.catalogue.covers(kind) {
                        let message =
                            format!("{named} does not exist, and the draft does not define it.");
                        reach.issues.push(error_at(own, &link.field, message));
                    }
                }
                Role::Account => self.account(own, &link, reach),
                Role::Credential => self.credential(own, &link, reach),
                // Read for every workload, not only for drafts.
                Role::Values | Role::Substitution => {}
            }
        }
    }

    fn account(&self, own: &PlanObjectRef, link: &Link, reach: &mut Reach) {
        let named = link.target.title();
        match self.lookups.get(&link.target) {
            Some(Lookup::Found { version, .. }) => {
                reach
                    .inputs
                    .push(fact(&named, format!("Exists, version {version}")));
            }
            Some(Lookup::Missing) => reach.issues.push(error_at(
                own,
                &link.field,
                format!("{named} does not exist, so Flux cannot act as it."),
            )),
            Some(Lookup::Unread(gap)) => {
                reach.partial.push(about(gap.clone(), own));
                reach.blocked.get_or_insert_with(|| {
                    format!("{named} could not be checked, so this change can only be exported.")
                });
            }
            None => {}
        }
    }

    fn credential(&self, own: &PlanObjectRef, link: &Link, reach: &mut Reach) {
        let named = link.target.title();
        match self.lookups.get(&link.target) {
            Some(Lookup::Missing) => reach.issues.push(error_at(
                own,
                &link.field,
                format!("{named} does not exist. Reference an existing one."),
            )),
            Some(Lookup::Unread(gap)) => reach.partial.push(about(gap.clone(), own)),
            Some(Lookup::Found { .. }) | None => {}
        }
    }

    /// Pins what one `Kustomization` or `HelmRelease` is built from, and withholds its patch.
    /// `subject` is set when the draft defines it.
    pub(super) fn workload(
        &self,
        object: &DynamicObject,
        subject: Option<&Subject>,
        reach: &mut Reach,
    ) {
        let own = plan_ref(object);
        let title = Key::of(object).title();
        let before = reach.partial.len();
        if own.kind == "Kustomization" {
            self.kustomization(&own, &title, object, subject, reach);
        } else {
            self.release(&own, &title, object, subject, reach);
        }
        let mut reasons = vec![if own.kind == "Kustomization" {
            "KubeCove does not build Kustomize overlays here.".to_owned()
        } else {
            "KubeCove does not render Helm charts here.".to_owned()
        }];
        reasons.extend(
            reach.partial[before..]
                .iter()
                .map(|partial| partial.message.clone()),
        );
        reach.differences.push(DefinitionDifference {
            basis: DefinitionBasis::LocalRender,
            object: own,
            before_yaml: None,
            after_yaml: None,
            withheld_reason: Some(reasons.join(" ")),
        });
    }

    fn kustomization(
        &self,
        own: &PlanObjectRef,
        title: &str,
        object: &DynamicObject,
        subject: Option<&Subject>,
        reach: &mut Reach,
    ) {
        if let Some(source) = links::of(object)
            .into_iter()
            .find(|link| link.role == Role::Content)
        {
            self.artifact(own, title, &source.target, false, reach);
        }
        let mut add = |label: &str, value: String| {
            reach.inputs.push(fact(&format!("{title} {label}"), value));
        };
        add("path", path(object));
        let components = names(object, "components");
        if !components.is_empty() {
            add("components", joined(components));
        }
        let inline = inline_variables(object);
        if !inline.is_empty() {
            add("substitutions", joined(&inline));
        }
        if object.data.pointer("/spec/decryption").is_some() {
            reach.partial.push(partial(
                DefinitionPartialKind::MissingDecryption,
                format!("{title} decrypts files. KubeCove does not read the key, so encrypted fields are not compared."),
                own,
            ));
        }
        self.referenced(own, title, object, reach);
        self.lost_variables(own, title, object, subject, reach);
    }

    fn release(
        &self,
        own: &PlanObjectRef,
        title: &str,
        object: &DynamicObject,
        subject: Option<&Subject>,
        reach: &mut Reach,
    ) {
        let content = links::of(object)
            .into_iter()
            .find(|link| link.role == Role::Content);
        let chart = |object: &DynamicObject| {
            ["chart", "chartRef"]
                .map(|field| object.data.pointer(&format!("/spec/{field}")).cloned())
        };
        let changed = subject.is_some_and(|subject| {
            subject
                .live
                .as_ref()
                .is_none_or(|live| chart(live) != chart(object))
        });
        let from_reference = text(&object.data, "/spec/chartRef/name").is_some();
        let upstream_changed = content
            .as_ref()
            .is_some_and(|link| self.stale.contains(&link.target));
        // Flux generates a HelmChart for a template, and that one holds the artifact.
        let generated = text(&object.data, "/status/helmChart")
            .and_then(|chart| chart.split_once('/'))
            .map(|(namespace, name)| Key::new("HelmChart", namespace, name));
        let holder = if from_reference {
            content.as_ref().map(|link| link.target.clone())
        } else {
            generated
        };
        if let Some(holder) = holder {
            self.artifact(own, title, &holder, changed || upstream_changed, reach);
        } else {
            reach.partial.push(partial(
                DefinitionPartialKind::NeedsServer,
                format!("Flux has not fetched the chart of {title} yet."),
                own,
            ));
        }
        let mut add = |label: &str, value: String| {
            reach.inputs.push(fact(&format!("{title} {label}"), value));
        };
        let version = text(&object.data, "/spec/chart/spec/version").unwrap_or("*");
        if let Some(chart) = text(&object.data, "/spec/chart/spec/chart") {
            add("chart", format!("{chart}, version {version}"));
        }
        let files = names(object, "chart/spec/valuesFiles");
        if !files.is_empty() {
            add("values files", joined(files));
        }
        if let Some(values) = object
            .data
            .pointer("/spec/values")
            .and_then(Value::as_object)
        {
            add("inline values", joined(values.keys()));
        }
        let from_repository = content
            .as_ref()
            .is_some_and(|link| link.target.kind == "HelmRepository");
        if from_repository && !exact_version(version) {
            reach.partial.push(partial(
                DefinitionPartialKind::UndeclaredChartInput,
                format!("{title} accepts more than one chart version ({version}), so the chart it gets is not declared."),
                own,
            ));
        }
        if set(object, "/spec/chart/spec/ignoreMissingValuesFiles") {
            reach.partial.push(partial(
                DefinitionPartialKind::UndeclaredChartInput,
                format!("{title} ignores missing values files, so a missing one goes unnoticed."),
                own,
            ));
        }
        self.referenced(own, title, object, reach);
    }

    /// The exact artifact, or why there is none to compare with.
    fn artifact(
        &self,
        own: &PlanObjectRef,
        title: &str,
        source: &Key,
        outdated: bool,
        reach: &mut Reach,
    ) {
        let label = format!("{title} artifact");
        let from = source.title();
        let found = self.catalogue.get(source).and_then(artifact);
        if outdated || self.stale.contains(source) {
            reach.inputs.push(fact(&label, "Not fetched yet"));
            reach.partial.push(partial(
                DefinitionPartialKind::NeedsServer,
                format!("{from} has no artifact for this change yet. Preview again after Flux fetched it."),
                own,
            ));
        } else if let Some(found) = found {
            reach
                .inputs
                .push(fact(&label, format!("{found} from {from}")));
        } else {
            reach.inputs.push(fact(&label, "Not known"));
            reach.partial.push(partial(
                DefinitionPartialKind::NeedsServer,
                format!("{from} reports no artifact to compare with."),
                own,
            ));
        }
    }

    /// `ConfigMaps` and Secrets with values or substitutions.
    fn referenced(
        &self,
        own: &PlanObjectRef,
        title: &str,
        object: &DynamicObject,
        reach: &mut Reach,
    ) {
        for link in links::of(object) {
            let (missing_kind, what) = match link.role {
                Role::Values => (DefinitionPartialKind::UndeclaredChartInput, "values"),
                Role::Substitution => (DefinitionPartialKind::MissingSubstitution, "substitutions"),
                _ => continue,
            };
            let named = link.target.title();
            match self.lookups.get(&link.target) {
                Some(Lookup::Missing) => {
                    let message = format!("{named} does not exist, so its {what} are missing.");
                    if !link.optional {
                        reach
                            .issues
                            .push(error_at(own, &link.field, message.clone()));
                    }
                    reach.partial.push(partial(missing_kind, message, own));
                }
                Some(Lookup::Unread(gap)) => reach.partial.push(partial(
                    DefinitionPartialKind::InaccessibleValues,
                    gap.message.clone(),
                    own,
                )),
                Some(Lookup::Found { version, keys }) => {
                    let value = format!("{named}, version {version}");
                    let label = format!("{title} {what} from");
                    reach.inputs.push(fact(&label, value));
                    let Some(keys) = keys else {
                        reach.partial.push(partial(
                            DefinitionPartialKind::InaccessibleValues,
                            format!("The {what} in {named} are not read."),
                            own,
                        ));
                        continue;
                    };
                    let absent = link.key.as_ref().filter(|key| !keys.contains(*key));
                    if let Some(key) = absent {
                        let message = format!("{named} has no key {key}.");
                        if !link.optional {
                            reach
                                .issues
                                .push(error_at(own, &link.field, message.clone()));
                        }
                        reach.partial.push(partial(missing_kind, message, own));
                    }
                }
                None => {}
            }
        }
    }

    /// Variables that the live definition, or another one of the same overlay, sets and this one
    /// does not. Flux replaces an unknown variable with nothing.
    fn lost_variables(
        &self,
        own: &PlanObjectRef,
        title: &str,
        object: &DynamicObject,
        subject: Option<&Subject>,
        reach: &mut Reach,
    ) {
        if subject.is_none() {
            return;
        }
        let known = self.variables(object);
        let mut expected = subject
            .and_then(|subject| subject.live.as_ref())
            .map_or_default(|live| self.variables(live));
        for sibling in overlay_siblings(self.catalogue, &Key::of(object), object) {
            expected.extend(self.variables(sibling));
        }
        let lost: Vec<_> = expected.difference(&known).cloned().collect();
        if !lost.is_empty() {
            reach.partial.push(partial(
                DefinitionPartialKind::MissingSubstitution,
                format!(
                    "{title} sets no value for {}, which its live version or another definition of this path sets. Flux fills in nothing for an unknown variable.",
                    joined(lost)
                ),
                own,
            ));
        }
    }

    /// Names only. A Secret can hold more, and its keys are not read.
    fn variables(&self, object: &DynamicObject) -> BTreeSet<String> {
        let mut variables = inline_variables(object);
        for link in links::of(object) {
            if link.role == Role::Substitution
                && let Some(Lookup::Found {
                    keys: Some(keys), ..
                }) = self.lookups.get(&link.target)
            {
                variables.extend(keys.iter().cloned());
            }
        }
        variables
    }
}

/// `revision (digest)` of the artifact that the source offers.
pub(super) fn artifact(source: &DynamicObject) -> Option<String> {
    let revision = text(&source.data, "/status/artifact/revision")?;
    Some(match text(&source.data, "/status/artifact/digest") {
        Some(digest) if !revision.contains(digest) => format!("{revision} ({digest})"),
        _ => revision.to_owned(),
    })
}

/// Whether a chart version names one release and not a range.
fn exact_version(version: &str) -> bool {
    let core = version
        .trim_start_matches('v')
        .split(['-', '+'])
        .next()
        .unwrap_or_default();
    core.split('.').count() == 3
        && core
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
        && !version.contains([' ', ',', '|'])
}

pub(super) fn partial(
    kind: DefinitionPartialKind,
    message: String,
    object: &PlanObjectRef,
) -> DefinitionPartial {
    DefinitionPartial {
        kind,
        message,
        object: Some(object.clone()),
    }
}

fn about(gap: DefinitionPartial, object: &PlanObjectRef) -> DefinitionPartial {
    partial(gap.kind, gap.message, object)
}

#[cfg(test)]
mod tests {
    use super::exact_version;

    #[test]
    fn only_a_full_version_pins_a_chart() {
        for version in ["1.2.3", "v1.2.3", "1.2.3-rc.1", "1.2.3+build"] {
            assert!(exact_version(version), "{version}");
        }
        for version in [
            "*",
            "",
            "1.2",
            "1.x.x",
            "^1.2.3",
            ">=1.2.3",
            "1.2.3 - 1.3.0",
            "1.2.3 || 2",
        ] {
            assert!(!exact_version(version), "{version}");
        }
    }
}
