//! The fields of a `kustomization.yaml` and their arguments.

use super::report::{Location, Report};
use super::yaml::{field_line, item_line, parse_documents};
use crate::models::{ManifestDiagnosticCode as Code, PlanItemOrigin};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

pub(super) const FILE_NAMES: [&str; 3] =
    ["kustomization.yaml", "kustomization.yml", "Kustomization"];

const SUPPORTED_FIELDS: &[&str] = &[
    "apiVersion",
    "kind",
    "metadata",
    "resources",
    "bases",
    "components",
    "namespace",
    "namePrefix",
    "nameSuffix",
    "labels",
    "commonLabels",
    "commonAnnotations",
    "images",
    "imageTags",
    "replicas",
    "patches",
    "patchesStrategicMerge",
    "patchesJson6902",
    "configMapGenerator",
    "secretGenerator",
    "generatorOptions",
    "replacements",
    "sortOptions",
];

/// Real kustomize fields that need plugins, a network, another program or a custom schema, with
/// the reason to show.
const UNSUPPORTED_FIELDS: &[(&str, &str)] = &[
    ("openapi", "KubeCove does not load custom OpenAPI schemas."),
    (
        "crds",
        "KubeCove does not read name references from CRD files.",
    ),
    (
        "configurations",
        "KubeCove does not load custom transformer configurations.",
    ),
    ("generators", "KubeCove does not run generator plugins."),
    ("transformers", "KubeCove does not run transformer plugins."),
    ("validators", "KubeCove does not run validator plugins."),
    ("helmCharts", "KubeCove does not render Helm charts here."),
    ("helmGlobals", "KubeCove does not render Helm charts here."),
    (
        "helmChartInflationGenerator",
        "KubeCove does not render Helm charts here.",
    ),
    (
        "vars",
        "KubeCove does not resolve vars. Use replacements instead.",
    ),
    (
        "buildMetadata",
        "KubeCove does not add build metadata to objects.",
    ),
];

pub(super) type Strings = BTreeMap<String, String>;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct LabelArgs {
    pub pairs: Strings,
    pub include_selectors: bool,
    pub include_templates: bool,
    pub fields: Vec<CustomFieldSpec>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct CustomFieldSpec {
    pub path: String,
    pub group: String,
    pub version: String,
    pub kind: String,
    pub create: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct ImageArgs {
    pub name: String,
    pub new_name: String,
    pub new_tag: String,
    pub tag_suffix: String,
    pub digest: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct ReplicaArgs {
    pub name: String,
    pub count: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Selector {
    pub group: String,
    pub version: String,
    pub kind: String,
    pub name: String,
    pub namespace: String,
    pub annotation_selector: String,
    pub label_selector: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct PatchArgs {
    pub path: String,
    pub patch: String,
    pub target: Option<Selector>,
    pub options: PatchOptions,
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct PatchOptions {
    pub allow_name_change: bool,
    pub allow_kind_change: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct GeneratorOptions {
    pub labels: Strings,
    pub annotations: Strings,
    pub disable_name_suffix_hash: bool,
    pub immutable: bool,
}

impl GeneratorOptions {
    /// The generator's own labels and annotations win. A flag that is set anywhere stays set.
    pub(super) fn with_defaults(mut self, shared: &Self) -> Self {
        for (key, value) in &shared.labels {
            self.labels
                .entry(key.clone())
                .or_insert_with(|| value.clone());
        }
        for (key, value) in &shared.annotations {
            self.annotations
                .entry(key.clone())
                .or_insert_with(|| value.clone());
        }
        self.disable_name_suffix_hash |= shared.disable_name_suffix_hash;
        self.immutable |= shared.immutable;
        self
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct GeneratorArgs {
    pub name: String,
    pub namespace: String,
    pub behavior: String,
    pub literals: Vec<String>,
    pub files: Vec<String>,
    pub envs: Vec<String>,
    /// The old name for one entry of `envs`.
    pub env: String,
    pub options: GeneratorOptions,
    /// Only a `secretGenerator` has one.
    #[serde(rename = "type")]
    pub secret_type: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct ReplacementArgs {
    pub path: String,
    pub source: Option<ReplacementSource>,
    pub source_value: Option<String>,
    pub targets: Vec<ReplacementTarget>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct ReplacementSource {
    pub group: String,
    pub version: String,
    pub kind: String,
    pub name: String,
    pub namespace: String,
    pub field_path: String,
    pub options: ReplacementOptions,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct ReplacementTarget {
    pub select: Option<Selector>,
    pub reject: Vec<Selector>,
    pub field_paths: Vec<String>,
    pub options: ReplacementOptions,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct ReplacementOptions {
    pub delimiter: String,
    pub index: i64,
    pub encoding: String,
    pub create: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct SortOptions {
    pub order: String,
    pub legacy_sort_options: Option<LegacySortOptions>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct LegacySortOptions {
    pub order_first: Vec<String>,
    pub order_last: Vec<String>,
}

/// One parsed kustomization file.
#[derive(Debug)]
pub(super) struct Kustomization<'a> {
    /// The directory, without a trailing slash. Empty for the project root.
    pub dir: String,
    file: String,
    text: &'a str,
    fields: Map<String, Value>,
    pub is_component: bool,
}

impl<'a> Kustomization<'a> {
    /// Reports every problem of the file itself. `None` means it cannot be used at all.
    pub(super) fn parse(dir: &str, file: &str, text: &'a str, report: &mut Report) -> Option<Self> {
        let mut parsed = Self {
            dir: dir.to_owned(),
            file: file.to_owned(),
            text,
            fields: Map::new(),
            is_component: false,
        };
        let documents = match parse_documents(text, &mut report.budget.yaml) {
            Ok(documents) => documents,
            Err(failure) => {
                let location = parsed.line(Some(failure.line));
                report.error(failure.code, failure.message, &location);
                return None;
            }
        };
        let invalid = |report: &mut Report, message: &str| {
            report.error(Code::InvalidKustomization, message, &parsed.line(Some(1)));
        };
        let mut documents = documents.into_iter();
        let mut root = documents.next().map(|document| document.value);
        if documents.next().is_some() {
            invalid(report, "A kustomization file holds exactly one document.");
            return None;
        }
        if let Some(value) = &mut root {
            drop_null_fields(value);
        }
        let fields = match root {
            Some(Value::Object(fields)) => fields,
            Some(_) => {
                invalid(
                    report,
                    "A kustomization file must hold fields, not a list or text.",
                );
                return None;
            }
            None => Map::new(),
        };
        if fields
            .keys()
            .all(|key| key == "apiVersion" || key == "kind")
        {
            invalid(report, "The kustomization file is empty.");
            return None;
        }

        parsed.fields = fields;
        parsed.is_component = parsed.check_type(report)?;
        parsed.check_fields(report);
        Some(parsed)
    }

    fn check_type(&self, report: &mut Report) -> Option<bool> {
        let text = |field: &str| match self.fields.get(field) {
            None => Some(""),
            Some(value) => value.as_str(),
        };
        let is_component = match text("kind") {
            Some("" | "Kustomization") => false,
            Some("Component") => true,
            _ => {
                report.error(
                    Code::InvalidKustomization,
                    "The kind must be Kustomization or Component.",
                    &self.at("kind"),
                );
                return None;
            }
        };
        let expected = if is_component {
            "kustomize.config.k8s.io/v1alpha1"
        } else {
            "kustomize.config.k8s.io/v1beta1"
        };
        if !text("apiVersion").is_some_and(|version| version.is_empty() || version == expected) {
            report.error(
                Code::InvalidKustomization,
                format!("The apiVersion of this kind must be {expected}."),
                &self.at("apiVersion"),
            );
            return None;
        }
        Some(is_component)
    }

    fn check_fields(&self, report: &mut Report) {
        for (field, value) in &self.fields {
            if let Some((_, reason)) = UNSUPPORTED_FIELDS.iter().find(|(name, _)| name == field) {
                // An empty list changes nothing.
                if !is_empty(value) {
                    report.error(Code::UnsupportedKustomizeFeature, *reason, &self.at(field));
                }
            } else if !SUPPORTED_FIELDS.contains(&field.as_str()) {
                let mut location = self.at(field);
                location.field_path = None;
                report.error(
                    Code::InvalidKustomization,
                    "The kustomization has a field that kustomize does not know.",
                    &location,
                );
            }
        }
    }

    fn line(&self, line: Option<u32>) -> Location {
        Location {
            origin: PlanItemOrigin {
                path: self.file.clone(),
                line,
            },
            field_path: None,
        }
    }

    /// The top of the file.
    pub(super) fn top(&self) -> Location {
        self.line(None)
    }

    pub(super) fn at(&self, field: &str) -> Location {
        Location {
            field_path: Some(field.to_owned()),
            ..self.line(field_line(self.text, field))
        }
    }

    fn item(&self, field: &str, index: usize) -> Location {
        Location {
            field_path: Some(format!("{field}[{index}]")),
            ..self.line(item_line(self.text, field, index))
        }
    }

    /// The field, or its default when it is absent or has the wrong shape. The latter is reported.
    pub(super) fn field<T: DeserializeOwned + Default>(
        &self,
        field: &str,
        report: &mut Report,
    ) -> T {
        let Some(value) = self.fields.get(field) else {
            return T::default();
        };
        T::deserialize(value).unwrap_or_else(|_| {
            // The serde error can quote a value, so it is left out.
            report.error(Code::InvalidKustomization, WRONG_SHAPE, &self.at(field));
            T::default()
        })
    }

    pub(super) fn has(&self, field: &str) -> bool {
        self.fields.contains_key(field)
    }

    /// The entries of a list field with their places. Entries with the wrong shape are reported
    /// and left out.
    pub(super) fn list<T: DeserializeOwned>(
        &self,
        field: &str,
        report: &mut Report,
    ) -> Vec<(Location, T)> {
        let items = match self.fields.get(field) {
            None => return Vec::new(),
            Some(Value::Array(items)) => items,
            Some(_) => {
                report.error(Code::InvalidKustomization, WRONG_SHAPE, &self.at(field));
                return Vec::new();
            }
        };
        let mut entries = Vec::with_capacity(items.len());
        for (index, item) in items.iter().enumerate() {
            let location = self.item(field, index);
            match T::deserialize(item) {
                Ok(entry) => entries.push((location, entry)),
                Err(_) => report.error(Code::InvalidKustomization, WRONG_SHAPE, &location),
            }
        }
        entries
    }
}

const WRONG_SHAPE: &str =
    "Kustomize does not accept this value. Check its field names, and quote numbers and booleans.";

fn is_empty(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Array(items) => items.is_empty(),
        Value::Object(fields) => fields.is_empty(),
        _ => false,
    }
}

/// An explicit null is the same as an absent field here.
pub(super) fn drop_null_fields(value: &mut Value) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(drop_null_fields),
        Value::Object(fields) => {
            fields.retain(|_, value| !value.is_null());
            fields.values_mut().for_each(drop_null_fields);
        }
        _ => {}
    }
}
