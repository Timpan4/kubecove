//! What the profile section says, as `resource-profile.ts` says it: one row for each condition,
//! field and linked object, and which objects can be opened.

use crate::inspector::delivery_trace::zoned_timestamp;
use crate::preferences::TimestampTimezone;
use crate::ui::Tone;
use kubecove_lib::models::{
    ProfileCondition, ProfileFact, ProfileLink, ProfileLinkState, ProfileObject, ProfileTarget,
    ProfileTone, ResourceFields, ResourceProfile, ResourceSummary,
};
use std::collections::BTreeSet;

pub(super) struct Row {
    pub(super) label: String,
    pub(super) value: Option<String>,
    pub(super) badges: Vec<(String, Tone)>,
    pub(super) note: Option<String>,
    pub(super) open: Option<Open>,
}

pub(super) struct Open {
    pub(super) label: String,
    pub(super) resource: ResourceSummary,
}

/// What to ask for an open resource, or `None` when no profile can cover it.
pub(super) fn target(
    resource: &ResourceSummary,
    uid: Option<String>,
    disabled: &BTreeSet<String>,
) -> Option<ProfileTarget> {
    let listed = resource.api_version.as_deref();
    let api_version = if resource.dynamic == Some(true) {
        listed?
    } else {
        let version = match resource.kind.as_str() {
            "Pod" => "v1",
            "ReplicaSet" | "Deployment" | "StatefulSet" | "DaemonSet" => "apps/v1",
            _ => return None,
        };
        if listed.is_some_and(|listed| listed != version) {
            return None;
        }
        version
    };
    Some(ProfileTarget {
        api_version: api_version.to_owned(),
        kind: resource.kind.clone(),
        namespace: Some(resource.namespace.clone()?),
        name: resource.name.clone(),
        uid,
        disabled: disabled.iter().cloned().collect(),
    })
}

/// The detail to open for a linked object, or `None` when no live read found it.
fn object_resource(object: &ProfileObject) -> Option<ResourceSummary> {
    object.uid.as_ref()?;
    let custom = object
        .plural
        .as_ref()
        .and_then(|plural| Some((object.api_version.split_once('/')?, plural)));
    Some(ResourceSummary::from(ResourceFields {
        kind: object.kind.clone(),
        cluster: object.cluster.clone(),
        name: object.name.clone(),
        namespace: object.namespace.clone(),
        age: String::new(),
        api_version: Some(object.api_version.clone()),
        group: custom.map(|((group, _), _)| group.to_owned()),
        version: custom.map(|((_, version), _)| version.to_owned()),
        plural: custom.map(|(_, plural)| plural.clone()),
        namespaced: custom.map(|_| object.namespace.is_some()),
        dynamic: custom.map(|_| true),
        health: Default::default(),
        health_assessment: Default::default(),
        created_at: None,
        status: None,
        ready: None,
        restarts: None,
        owner_ref: None,
        uid: object.uid.clone(),
        controller_owner: None,
        argo_app: None,
        helm_release: None,
        git_ops_ownership_partial: false,
        git_ops_owner: None,
        printer: None,
    }))
}

pub(super) fn rows(profile: &ResourceProfile, timezone: TimestampTimezone) -> Vec<Row> {
    let conditions = profile.conditions.iter().map(condition_row);
    let facts = profile.facts.iter().map(|fact| fact_row(fact, timezone));
    conditions
        .chain(facts)
        .chain(profile.links.iter().map(link_row))
        .collect()
}

/// The badges of a condition whose status reads as `status`.
fn condition_badges(condition: &ProfileCondition, status: String) -> Vec<(String, Tone)> {
    let tone = match condition.tone {
        ProfileTone::Good => Tone::Success,
        ProfileTone::Attention => Tone::Warning,
        ProfileTone::Neutral => Tone::Neutral,
    };
    // A value for an earlier generation says nothing about the object as it is now.
    if condition.stale {
        vec![
            (status, Tone::Neutral),
            ("Earlier generation".to_owned(), Tone::Warning),
        ]
    } else {
        vec![(status, tone)]
    }
}

fn condition_note(condition: &ProfileCondition) -> Option<String> {
    let note: Vec<_> = [condition.reason.as_deref(), condition.message.as_deref()]
        .into_iter()
        .flatten()
        .collect();
    (!note.is_empty()).then(|| note.join(" · "))
}

fn status(condition: &ProfileCondition) -> &str {
    condition.status.as_deref().unwrap_or("Not reported")
}

/// Whether it reports a problem of the object as it is now.
pub(in crate::inspector) fn needs_attention(condition: &ProfileCondition) -> bool {
    condition.tone == ProfileTone::Attention && !condition.stale
}

fn condition_row(condition: &ProfileCondition) -> Row {
    Row {
        label: condition.condition_type.clone(),
        value: None,
        badges: condition_badges(condition, status(condition).to_owned()),
        note: condition_note(condition),
        open: None,
    }
}

fn fact_row(fact: &ProfileFact, timezone: TimestampTimezone) -> Row {
    let mut shown: Vec<_> = fact
        .values
        .iter()
        .map(|cell| match &cell.time {
            Some(time) => format!("{} ({})", zoned_timestamp(time, timezone), cell.text),
            None => cell.text.clone(),
        })
        .collect();
    if fact.omitted > 0 {
        shown.push(format!("{} more", fact.omitted));
    }
    let is_set = !shown.is_empty();
    Row {
        label: fact.label.clone(),
        value: is_set.then(|| shown.join(", ")),
        badges: if is_set {
            vec![]
        } else {
            vec![("Not set".to_owned(), Tone::Neutral)]
        },
        note: None,
        open: None,
    }
}

fn link_row(link: &ProfileLink) -> Row {
    let badge = match link.state {
        // Its button opens it.
        ProfileLinkState::Found => None,
        ProfileLinkState::Missing => Some(("Missing", Tone::Warning)),
        ProfileLinkState::Denied => Some(("Denied", Tone::Warning)),
        ProfileLinkState::Replaced => Some(("Replaced", Tone::Warning)),
        ProfileLinkState::Unowned => Some(("Not owned", Tone::Warning)),
        ProfileLinkState::Unsupported => Some(("Not checked", Tone::Neutral)),
        ProfileLinkState::Unavailable => Some(("Unavailable", Tone::Warning)),
        ProfileLinkState::NotSet => Some(("Not set", Tone::Neutral)),
    };
    let value = link.object.as_ref().map(|object| match &object.namespace {
        Some(namespace) => format!("{} {namespace}/{}", object.kind, object.name),
        None => format!("{} {}", object.kind, object.name),
    });
    let resource = link.object.as_ref().and_then(object_resource);
    // Why the linked object needs attention is on its own page. The workload says it too, since
    // that is where the user meets the problem.
    let problem = link.condition.as_ref().filter(|own| needs_attention(own));
    let note: Vec<_> = link
        .message
        .as_deref()
        .map(sentence)
        .into_iter()
        .chain(problem.and_then(condition_note))
        .collect();
    Row {
        label: link.label.clone(),
        badges: badge
            .map(|(label, tone)| (label.to_owned(), tone))
            .into_iter()
            .chain(link.condition.iter().flat_map(|condition| {
                let shown = format!("{}: {}", condition.condition_type, status(condition));
                condition_badges(condition, shown)
            }))
            .collect(),
        note: (!note.is_empty()).then(|| note.join(" ")),
        open: value.as_ref().zip(resource).map(|(value, resource)| Open {
            label: format!("Open {value}"),
            resource,
        }),
        value,
    }
}

pub(in crate::inspector) fn sentence(text: &str) -> String {
    let mut characters = text.chars();
    let first = characters.next().map(|first| first.to_ascii_uppercase());
    let end = if text.ends_with('.') { "" } else { "." };
    first
        .into_iter()
        .chain(characters)
        .chain(end.chars())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_condition_for_an_earlier_generation_does_not_read_as_current() {
        let mut condition = ProfileCondition {
            condition_type: "Ready".into(),
            status: Some("True".into()),
            tone: ProfileTone::Good,
            reason: Some("Ready".into()),
            message: Some("Up to date".into()),
            stale: true,
        };
        let row = condition_row(&condition);
        let [(value, tone), (warning, warning_tone)] = row.badges.as_slice() else {
            panic!("expected the value and its warning");
        };
        assert_eq!(
            (value.as_str(), warning.as_str()),
            ("True", "Earlier generation")
        );
        assert!(matches!(
            (tone, warning_tone),
            (Tone::Neutral, Tone::Warning)
        ));
        assert_eq!(row.note.as_deref(), Some("Ready · Up to date"));
        condition.stale = false;
        let row = condition_row(&condition);
        assert!(matches!(row.badges.as_slice(), [(_, Tone::Success)]));
    }

    // Failure mode: a workload shows its Certificate as found, and the failed condition is only on
    // the Certificate's own page.
    #[test]
    fn a_linked_object_says_why_it_needs_attention() {
        let mut link = ProfileLink {
            label: "Certificate".into(),
            object: None,
            state: ProfileLinkState::Found,
            message: Some("for Secret web-tls, mounted here".into()),
            condition: Some(ProfileCondition {
                condition_type: "Ready".into(),
                status: Some("False".into()),
                tone: ProfileTone::Attention,
                reason: Some("DoesNotExist".into()),
                message: Some("Secret does not exist".into()),
                stale: false,
            }),
        };
        let row = link_row(&link);
        assert!(matches!(row.badges.as_slice(), [(text, Tone::Warning)] if text == "Ready: False"));
        assert_eq!(
            row.note.as_deref(),
            Some("For Secret web-tls, mounted here. DoesNotExist · Secret does not exist")
        );
        link.condition.as_mut().unwrap().stale = true;
        assert_eq!(
            link_row(&link).note.as_deref(),
            Some("For Secret web-tls, mounted here.")
        );
    }
}
