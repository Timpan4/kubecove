//! Reads a profile's conditions, fields and references from one object.

use super::definition::{Condition, Field, GroupPath, KindRef, Link, Profile};
use crate::commands::helpers::validate_path_segment;
use crate::models::{PrinterCell, PrinterColumnType, ProfileCondition, ProfileFact, ProfileTone};
use chrono::{DateTime, Utc};
use kube::api::DynamicObject;
use kubecove_kube::commands::{field_path::FieldPath, printer_columns::cell};
use serde_json::Value;

/// Values shown for one list, and references followed from one.
pub(super) const MAX_ITEMS: usize = 20;

pub(super) struct Projected {
    pub(super) conditions: Vec<ProfileCondition>,
    pub(super) facts: Vec<ProfileFact>,
    pub(super) references: Vec<Reference>,
}

/// What one link names in the object.
pub(super) struct Reference {
    /// Index of the link in its profile.
    pub(super) link: usize,
    pub(super) name: Option<Named>,
}

pub(super) enum Named {
    /// A kind the link covers, as an index into its kinds.
    Kind { kind: usize, name: String },
    /// Another kind, or a name no object can have.
    Unsupported(String),
}

/// The error says which field is not what the profile expects.
pub(super) fn project(
    profile: &Profile,
    object: &DynamicObject,
    now: DateTime<Utc>,
) -> Result<Projected, String> {
    let data = &object.data;
    let mut references = Vec::new();
    for (index, link) in profile.links.iter().enumerate() {
        references.extend(
            names(link, data)?
                .into_iter()
                .map(|name| Reference { link: index, name }),
        );
    }
    Ok(Projected {
        conditions: conditions(&profile.conditions, data, object.metadata.generation)?,
        facts: profile
            .fields
            .iter()
            .map(|field| fact(field, data, now))
            .collect::<Result<_, _>>()?,
        references,
    })
}

/// The first condition with a wanted status, which says whether the object works.
pub(super) fn headline(profile: &Profile, object: &DynamicObject) -> Option<ProfileCondition> {
    let wanted = profile.conditions.iter().find(|own| own.good.is_some())?;
    conditions(
        std::slice::from_ref(wanted),
        &object.data,
        object.metadata.generation,
    )
    .ok()?
    .pop()
}

fn conditions(
    wanted: &[Condition],
    data: &Value,
    generation: Option<i64>,
) -> Result<Vec<ProfileCondition>, String> {
    let reported = match &data["status"]["conditions"] {
        Value::Null => &[][..],
        Value::Array(reported) => reported,
        _ => return Err("status.conditions is not a list".into()),
    };
    let shown = wanted.iter().map(|wanted| {
        let own = reported
            .iter()
            .find(|own| own["type"].as_str() == Some(&wanted.condition_type));
        let text = |key: &str| {
            let text = cell(PrinterColumnType::String, own?.get(key)?, Utc::now())?.text;
            (!text.is_empty()).then_some(text)
        };
        let status = text("status");
        let tone = match (wanted.good.as_deref(), status.as_deref()) {
            (Some(good), Some(status)) if good == status => ProfileTone::Good,
            (Some(_), Some("True" | "False")) => ProfileTone::Attention,
            _ => ProfileTone::Neutral,
        };
        let observed = own.and_then(|own| own["observedGeneration"].as_i64());
        ProfileCondition {
            condition_type: wanted.condition_type.clone(),
            tone,
            reason: text("reason"),
            message: text("message"),
            stale: observed
                .zip(generation)
                .is_some_and(|(seen, now)| seen < now),
            status,
        }
    });
    Ok(shown.collect())
}

fn fact(field: &Field, data: &Value, now: DateTime<Utc>) -> Result<ProfileFact, String> {
    let read = |item: &Value| -> Result<Option<PrinterCell>, String> {
        let value = match &field.path {
            Some(path) => path.find(item),
            None => Some(item),
        };
        value
            .map(|value| {
                cell(field.value_type, value, now)
                    .ok_or_else(|| format!("{} does not hold the expected type", field.label))
            })
            .transpose()
    };
    let (mut values, mut omitted) = (Vec::new(), 0);
    match &field.list {
        None => values.extend(read(data)?),
        Some(list) => {
            let items = items(list, data, &field.label)?;
            omitted = items.len().saturating_sub(MAX_ITEMS);
            for item in items.iter().take(MAX_ITEMS) {
                values.extend(read(item)?);
            }
        }
    }
    Ok(ProfileFact {
        label: field.label.clone(),
        values,
        omitted,
    })
}

fn items<'a>(list: &FieldPath, data: &'a Value, label: &str) -> Result<&'a [Value], String> {
    match list.find(data) {
        None => Ok(&[]),
        Some(Value::Array(items)) => Ok(items),
        Some(_) => Err(format!("{label} is not a list")),
    }
}

/// What `link` names in an object's fields. A list names each object once, and leaves out the
/// items that name none.
pub(super) fn names(link: &Link, data: &Value) -> Result<Vec<Option<Named>>, String> {
    let Some(list) = &link.list else {
        return Ok(vec![named(link, data)?]);
    };
    let mut names: Vec<Option<Named>> = Vec::new();
    for item in items(list, data, &link.label)? {
        if let Some(name) = named(link, item)?
            && !names.iter().flatten().any(|own| own.same(&name))
        {
            names.push(Some(name));
        }
    }
    Ok(names)
}

impl Named {
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Kind { kind, name }, Self::Kind { kind: k, name: n }) => kind == k && name == n,
            (Self::Unsupported(text), Self::Unsupported(other)) => text == other,
            _ => false,
        }
    }
}

fn named(link: &Link, item: &Value) -> Result<Option<Named>, String> {
    let text = |path: &FieldPath| match path.find(item) {
        None => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.as_str()).filter(|text| !text.is_empty())),
        Some(_) => Err(format!("{} does not hold a name", link.label)),
    };
    let Some(name) = text(&link.name)? else {
        return Ok(None);
    };
    let kind = link.kind.as_ref().map(text).transpose()?.flatten();
    let default = &link.kinds[0].resource;
    let kind = kind.unwrap_or(&default.kind);
    // A named version is matched too: the cluster can have stopped serving it.
    let (group, version) = match &link.group {
        None => (None, None),
        Some(GroupPath::Group(path)) => (text(path)?, None),
        Some(GroupPath::ApiVersion(path)) => (None, text(path)?),
    };
    let known = link.kinds.iter().position(|own| match version {
        Some(version) => own.resource.api_version == version && own.resource.kind == kind,
        None => own.is(group.unwrap_or(&default.group), kind),
    });
    Ok(Some(match known {
        Some(kind) if validate_path_segment(name, "name").is_ok() => Named::Kind {
            kind,
            name: name.to_string(),
        },
        _ => {
            let shown = format!("{kind} {name}");
            let api = version.or(group).unwrap_or(&default.group);
            let shown = if api.is_empty() {
                shown
            } else {
                format!("{shown} ({api})")
            };
            Named::Unsupported(
                shown
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(256)
                    .collect(),
            )
        }
    }))
}

impl KindRef {
    pub(super) fn is(&self, group: &str, kind: &str) -> bool {
        self.resource.group == group && self.resource.kind == kind
    }
}
