//! Profiles as data. A bundled file is checked as a whole before anything uses it, so a wrong
//! kind, path or link removes the profile and leaves the generic view.

use crate::commands::helpers::{validate_api_resource, validate_path_segment};
use crate::models::PrinterColumnType;
use kube::api::ApiResource;
use kubecove_kube::commands::{builtin_kinds::builtin_kind, field_path::FieldPath};
use serde::Deserialize;
use std::{collections::HashSet, sync::LazyLock};

const MAX_ENTRIES: usize = 16;

const BUNDLED: [&str; 2] = [
    include_str!("data/keda-scaledobject.json"),
    include_str!("data/cert-manager-certificate.json"),
];

static PROFILES: LazyLock<Vec<Profile>> = LazyLock::new(|| {
    BUNDLED
        .iter()
        .filter_map(|text| Profile::from_json(text).ok())
        .collect()
});

/// The valid bundled profiles.
pub(super) fn bundled() -> &'static [Profile] {
    &PROFILES
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Document {
    id: String,
    title: String,
    group: String,
    versions: Vec<String>,
    kind: String,
    plural: String,
    conditions: Vec<Condition>,
    fields: Vec<FieldDocument>,
    links: Vec<LinkDocument>,
    #[serde(default)]
    latest_owned: Vec<OwnedDocument>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Condition {
    #[serde(rename = "type")]
    pub(super) condition_type: String,
    /// The status that needs no attention. Without one, no status does.
    pub(super) good: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FieldDocument {
    label: String,
    list: Option<String>,
    path: Option<String>,
    #[serde(rename = "type")]
    value_type: PrinterColumnType,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LinkDocument {
    label: String,
    list: Option<String>,
    name: String,
    kind: Option<String>,
    api_version: Option<String>,
    group: Option<String>,
    kinds: Vec<KindDocument>,
    #[serde(default)]
    owned: bool,
    created_before: Option<String>,
    backlink: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OwnedDocument {
    label: String,
    kind: KindDocument,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct KindDocument {
    api_version: String,
    kind: String,
    plural: String,
    #[serde(default)]
    cluster_scoped: bool,
}

/// A namespaced custom kind and what to show of it.
pub(super) struct Profile {
    /// What a saved off switch names, so it never changes.
    pub(super) id: String,
    pub(super) title: String,
    pub(super) group: String,
    pub(super) versions: Vec<String>,
    pub(super) kind: String,
    pub(super) plural: String,
    pub(super) conditions: Vec<Condition>,
    pub(super) fields: Vec<Field>,
    pub(super) links: Vec<Link>,
    /// Kinds whose newest object owned by the open one is linked.
    pub(super) latest_owned: Vec<(String, KindRef)>,
}

/// One scalar, or one from each item of a list.
pub(super) struct Field {
    pub(super) label: String,
    pub(super) list: Option<FieldPath>,
    /// `None` for a list whose items are the values.
    pub(super) path: Option<FieldPath>,
    pub(super) value_type: PrinterColumnType,
}

/// A reference by name and kind, or one from each item of a list.
pub(super) struct Link {
    pub(super) label: String,
    pub(super) list: Option<FieldPath>,
    pub(super) name: FieldPath,
    pub(super) kind: Option<FieldPath>,
    pub(super) group: Option<GroupPath>,
    /// The kinds it may name. The first is the default.
    pub(super) kinds: Vec<KindRef>,
    /// The open object must own what the link finds.
    pub(super) owned: bool,
    /// Index of the link whose object is made after this one's. An older one shows that this
    /// link's object was replaced.
    pub(super) created_before: Option<usize>,
    /// The label of the opposite link, from the named object to the profile's.
    pub(super) backlink: Option<String>,
}

pub(super) enum GroupPath {
    ApiVersion(FieldPath),
    Group(FieldPath),
}

pub(super) struct KindRef {
    pub(super) resource: ApiResource,
    pub(super) namespaced: bool,
    /// Custom kinds are opened by their API resource.
    pub(super) custom: bool,
}

impl Profile {
    pub(super) fn from_json(text: &str) -> Result<Self, String> {
        let document: Document = serde_json::from_str(text).map_err(|error| error.to_string())?;
        document.check()
    }

    pub(super) fn covers(&self, group: &str, kind: &str) -> bool {
        self.group == group && self.kind == kind
    }

    /// Each version it covers, as `group/version`.
    pub(super) fn api_versions(&self) -> Vec<String> {
        self.versions
            .iter()
            .map(|version| format!("{}/{version}", self.group))
            .collect()
    }

    pub(super) fn resource(&self, version: &str) -> ApiResource {
        ApiResource {
            group: self.group.clone(),
            version: version.to_string(),
            api_version: format!("{}/{version}", self.group),
            kind: self.kind.clone(),
            plural: self.plural.clone(),
        }
    }
}

impl Document {
    fn check(self) -> Result<Profile, String> {
        text(&self.title, "title")?;
        if self.id.is_empty()
            || !self
                .id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        {
            return Err("id is not lowercase letters, digits and dashes".into());
        }
        if self.versions.is_empty() || self.group.is_empty() {
            return Err("a profile needs a group and a version".into());
        }
        for (name, count) in [
            ("versions", self.versions.len()),
            ("conditions", self.conditions.len()),
            ("fields", self.fields.len()),
            ("links", self.links.len()),
            ("latestOwned", self.latest_owned.len()),
        ] {
            if count > MAX_ENTRIES {
                return Err(format!("{name} has more than {MAX_ENTRIES} entries"));
            }
        }
        unique(self.conditions.iter().map(|own| &own.condition_type))?;
        unique(self.fields.iter().map(|own| &own.label))?;
        let link_labels = self.links.iter().map(|own| &own.label);
        unique(link_labels.chain(self.latest_owned.iter().map(|own| &own.label)))?;
        if let Some(own) = self
            .conditions
            .iter()
            .find(|own| !matches!(own.good.as_deref(), None | Some("True" | "False")))
        {
            return Err(format!(
                "{}: good must be True or False",
                own.condition_type
            ));
        }

        let created_before = self
            .links
            .iter()
            .map(|link| self.later_link(link))
            .collect::<Result<Vec<_>, _>>()?;
        let profile = Profile {
            fields: collect(self.fields, FieldDocument::check)?,
            links: self
                .links
                .into_iter()
                .zip(created_before)
                .map(|(link, later)| link.check(later))
                .collect::<Result<_, _>>()?,
            latest_owned: collect(self.latest_owned, |own| Ok((own.label, own.kind.check()?)))?,
            id: self.id,
            title: self.title,
            group: self.group,
            versions: self.versions,
            kind: self.kind,
            plural: self.plural,
            conditions: self.conditions,
        };
        for version in &profile.versions {
            check_resource(&profile.resource(version))?;
        }
        Ok(profile)
    }

    fn later_link(&self, link: &LinkDocument) -> Result<Option<usize>, String> {
        let Some(wanted) = &link.created_before else {
            return Ok(None);
        };
        let later = self
            .links
            .iter()
            .position(|other| other.label == *wanted && other.label != link.label)
            .ok_or_else(|| format!("{}: no other link is called {wanted}", link.label))?;
        // Only an object that this one owns says when it first used the target.
        if link.list.is_some() || !self.links[later].owned {
            return Err(format!("{}: {wanted} does not show an order", link.label));
        }
        Ok(Some(later))
    }
}

impl FieldDocument {
    fn check(self) -> Result<Field, String> {
        if self.list.is_none() && self.path.is_none() {
            return Err(format!("{}: no path", self.label));
        }
        let from_item = self.list.is_some();
        Ok(Field {
            list: optional(self.list, false)?,
            path: optional(self.path, from_item)?,
            label: self.label,
            value_type: self.value_type,
        })
    }
}

impl LinkDocument {
    fn check(self, created_before: Option<usize>) -> Result<Link, String> {
        let label = self.label;
        let from_item = self.list.is_some();
        if self.kinds.is_empty() || self.kinds.len() > MAX_ENTRIES {
            return Err(format!("{label}: a link names 1 to {MAX_ENTRIES} kinds"));
        }
        if self.kind.is_none() && self.kinds.len() > 1 {
            return Err(format!("{label}: nothing says which kind it names"));
        }
        if from_item && (self.owned || self.backlink.is_some()) {
            return Err(format!("{label}: a list cannot be owned or linked back"));
        }
        if let Some(backlink) = &self.backlink {
            text(backlink, "backlink")?;
        }
        let group = match (self.api_version, self.group) {
            (Some(_), Some(_)) => return Err(format!("{label}: both apiVersion and group")),
            (Some(version), None) => Some(GroupPath::ApiVersion(path(&version, from_item)?)),
            (None, Some(group)) => Some(GroupPath::Group(path(&group, from_item)?)),
            (None, None) => None,
        };
        Ok(Link {
            list: optional(self.list, false)?,
            name: path(&self.name, from_item)?,
            kind: optional(self.kind, from_item)?,
            group,
            kinds: collect(self.kinds, KindDocument::check)?,
            owned: self.owned,
            created_before,
            backlink: self.backlink,
            label,
        })
    }
}

impl KindDocument {
    fn check(self) -> Result<KindRef, String> {
        let (group, version) = self
            .api_version
            .split_once('/')
            .unwrap_or(("", &self.api_version));
        let resource = ApiResource {
            group: group.to_string(),
            version: version.to_string(),
            api_version: self.api_version.clone(),
            kind: self.kind,
            plural: self.plural,
        };
        check_resource(&resource)?;
        let builtin = builtin_kind(&resource.kind).filter(|own| own.group == resource.group);
        let namespaced = !self.cluster_scoped;
        match builtin {
            Some(own)
                if own.table
                    && own.version == resource.version
                    && own.plural == resource.plural
                    && own.namespaced == namespaced => {}
            None if resource.group.contains('.') => {}
            _ => {
                return Err(format!(
                    "{} {} is not a kind KubeCove opens",
                    resource.api_version, resource.kind
                ));
            }
        }
        Ok(KindRef {
            custom: builtin.is_none(),
            namespaced,
            resource,
        })
    }
}

fn collect<T, U>(items: Vec<T>, check: impl Fn(T) -> Result<U, String>) -> Result<Vec<U>, String> {
    items.into_iter().map(check).collect()
}

fn check_resource(resource: &ApiResource) -> Result<(), String> {
    validate_api_resource(resource).map_err(|error| error.message)?;
    validate_path_segment(&resource.kind, "kind").map_err(|error| error.message)?;
    let is_kind = resource
        .kind
        .starts_with(|first: char| first.is_ascii_uppercase())
        && resource.kind.chars().all(|c| c.is_ascii_alphanumeric());
    let is_plural = resource.plural.chars().all(|c| c.is_ascii_lowercase());
    (is_kind && is_plural)
        .then_some(())
        .ok_or_else(|| format!("{} {} is not a kind", resource.kind, resource.plural))
}

fn text(value: &str, name: &str) -> Result<(), String> {
    let is_plain = !value.trim().is_empty() && !value.chars().any(char::is_control);
    is_plain
        .then_some(())
        .ok_or_else(|| format!("{name} is empty"))
}

fn unique<'a>(names: impl Iterator<Item = &'a String>) -> Result<(), String> {
    let mut seen = HashSet::new();
    for name in names {
        text(name, "label")?;
        if !seen.insert(name) {
            return Err(format!("{name} is there twice"));
        }
    }
    Ok(())
}

fn optional(text: Option<String>, from_item: bool) -> Result<Option<FieldPath>, String> {
    text.map(|text| path(&text, from_item)).transpose()
}

/// A path from the object into `spec` or `status`, or from a list item. None goes through a
/// `metadata` map: a KEDA trigger's can hold connection strings.
fn path(text: &str, from_item: bool) -> Result<FieldPath, String> {
    let path = FieldPath::parse(text).ok_or_else(|| format!("{text} is not a supported path"))?;
    let is_rooted = from_item || matches!(path.root(), Some("spec" | "status"));
    if !is_rooted || path.passes("metadata") {
        return Err(format!("{text} is not a field a profile may read"));
    }
    Ok(path)
}
