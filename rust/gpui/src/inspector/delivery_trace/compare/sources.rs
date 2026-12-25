//! Whether two copies follow one source, and which of them is behind it. A lag is claimed only when
//! the evidence proves it.
use super::super::objects::object_label;
use super::{Named, SideRead, Statement, is_identified, short_hashes};
use kubecove_lib::models::{
    DeliveryClaimConfirmation, DeliveryController, DeliveryDestinationState, DeliveryIdentity,
    DeliveryProvider, DeliveryRevision, DeliveryRevisionRole, DeliveryState,
};

const NOT_BEHIND: &str = "Neither side can be called behind.";

/// The one controller whose reports describe this copy, or why there is none.
fn sole_controller<'a>(side: Named<'a>) -> Result<&'a DeliveryController, String> {
    let name = side.name;
    let SideRead::Read(trace) = side.read else {
        return Err(format!("the delivery of {name} could not be read"));
    };
    if trace.identity == DeliveryIdentity::Replaced {
        return Err(format!("the copy in {name} was replaced"));
    }
    if !is_identified(trace) {
        return Err(format!("the copy in {name} could not be read"));
    }
    if trace.claims_conflict || trace.claims.len() > 1 {
        let count = trace.claims.len();
        return Err(format!("{count} controllers claim the copy in {name}"));
    }
    let Some(claim) = trace.claims.first() else {
        return Err(format!(
            "no Argo CD or Flux claim was found on the copy in {name}"
        ));
    };
    let owner = format!("{} {}", claim.kind, claim.name);
    let Some(controller) = trace.controllers.first() else {
        return Err(format!("{owner} in {name} could not be read"));
    };
    if claim.confirmation != DeliveryClaimConfirmation::Confirmed
        || controller.destination.state != DeliveryDestinationState::SameCluster
    {
        return Err(format!(
            "{owner} is not confirmed to manage the copy in {name}"
        ));
    }
    Ok(controller)
}

#[derive(Debug, PartialEq)]
struct Source {
    label: String,
    path: Option<String>,
    target: Option<String>,
    /// The field of a Flux ref that sets `target`: a branch and a tag can have one name.
    selector: Option<String>,
}

/// The controller's sources, or `None` when they were not all read.
fn sources(controller: &DeliveryController) -> Option<Vec<Source>> {
    let sources = &controller.sources;
    let unread = |source: &kubecove_lib::models::DeliverySource| {
        let object = source.object.as_ref();
        object.is_some_and(|object| source.label == object_label(object))
    };
    if sources.is_empty() || sources.iter().any(unread) {
        return None;
    }
    let configured = |index: usize| {
        controller.revisions.iter().find(|revision| {
            revision.role == DeliveryRevisionRole::Configured
                && revision.source_index.unwrap_or(0) == index
        })
    };
    let target = |index: usize| configured(index).map(|revision| revision.value.clone());
    let selector = |index: usize| {
        let evidence = &configured(index)?.evidence;
        if evidence.field == "spec.ref" {
            // Without a ref, Flux follows a default branch, or a default tag of an OCI repository.
            let oci = evidence.object.kind == "OCIRepository";
            return Some(if oci { "tag" } else { "branch" }.to_owned());
        }
        evidence.field.strip_prefix("spec.ref.").map(str::to_owned)
    };
    let is_kind = |index: usize, kind: &str| {
        let object = sources.get(index).and_then(|source| source.object.as_ref());
        object.is_some_and(|object| object.kind == kind)
    };
    // Flux names a chart and its repository apart, and Argo CD names them together.
    if sources.len() == 2 && is_kind(0, "HelmChart") && is_kind(1, "HelmRepository") {
        return Some(vec![Source {
            label: format!("{} (chart {})", sources[1].label, sources[0].label),
            path: None,
            target: target(0),
            selector: selector(0),
        }]);
    }
    // A chart repository without its chart does not say what is applied.
    if (0..sources.len()).any(|index| is_kind(index, "HelmRepository")) {
        return None;
    }
    let path = |path: &String| {
        let path = path.strip_prefix("./").unwrap_or(path);
        let path = path.strip_suffix('/').unwrap_or(path);
        (!path.is_empty()).then(|| path.to_owned())
    };
    Some(
        sources
            .iter()
            .enumerate()
            .map(|(index, source)| Source {
                label: source.label.clone(),
                path: source.path.as_ref().and_then(path),
                target: target(index),
                selector: selector(index),
            })
            .collect(),
    )
}

fn trim_address(label: &str) -> &str {
    let label = label.trim_end_matches('/');
    label.strip_suffix(".git").unwrap_or(label)
}

/// Addresses that may name the same repository over another transport, port or login.
fn address_keys(source: &Source) -> Vec<String> {
    let label = source.label.to_lowercase();
    let label = label.strip_suffix(" (values only)").unwrap_or(&label);
    let label = label.strip_suffix(')').unwrap_or(label);
    let (address, chart) = match label.split_once(" (chart ") {
        Some((address, chart)) => (address, Some(chart)),
        None => (label, None),
    };
    let address = address.split_once("://").map_or(address, |(_, rest)| rest);
    let (host, path) = address.split_once('/').unwrap_or((address, ""));
    let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
    let plain = match host.split_once(':') {
        // `git@host:org/repo` puts the path after the colon, where a URL has its port.
        Some((host, start)) if start.bytes().any(|byte| !byte.is_ascii_digit()) => {
            format!("{host}/{start}/{path}")
        }
        Some((host, _)) => format!("{host}/{path}"),
        None => format!("{host}/{path}"),
    };
    let plain = trim_address(&plain).to_owned();
    match chart {
        Some(chart) => vec![format!("{plain}/{chart}"), plain],
        None => vec![plain],
    }
}

fn describe(name: &str, sources: &[Source]) -> String {
    let parts: Vec<_> = sources
        .iter()
        .map(|source| {
            let mut text = source.label.clone();
            if let Some(target) = &source.target {
                text.push_str(&format!(" at {target}"));
            }
            if let Some(path) = &source.path {
                text.push_str(&format!(", path {path}"));
            }
            text
        })
        .collect();
    format!("{name} follows {}.", parts.join(" and "))
}

/// What a revision identifies, whichever controller wrote it: `main@sha1:6f2d1c8` names commit
/// `6f2d1c8`.
fn revision_key(value: &str) -> &str {
    let value = value.rsplit_once('@').map_or(value, |(_, tail)| tail);
    let value = value.strip_prefix("sha1:").unwrap_or(value);
    match value.rsplit_once('/') {
        Some((_, commit))
            if commit.len() == 40
                && commit
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')) =>
        {
            commit
        }
        _ => value,
    }
}

/// The controller's revisions for one role by source, or `None` when it does not report every
/// source.
fn revisions(controller: &DeliveryController, role: DeliveryRevisionRole) -> Option<Vec<&str>> {
    let found = reported(controller, role)?;
    // A report for earlier sources has no index, so its revisions belong to none of these.
    let mut indexed = found.iter().enumerate();
    indexed
        .all(|(index, revision)| revision.source_index == Some(index))
        .then(|| {
            found
                .iter()
                .map(|revision| revision_key(&revision.value))
                .collect()
        })
}

/// One revision per source for `role`. They can be from earlier sources.
fn reported(
    controller: &DeliveryController,
    role: DeliveryRevisionRole,
) -> Option<Vec<&DeliveryRevision>> {
    let mut found: Vec<_> = controller
        .revisions
        .iter()
        .filter(|revision| revision.role == role)
        .collect();
    found.sort_by_key(|revision| revision.source_index.unwrap_or(0));
    // Flux applies the artifact of its first source. Argo CD reports a revision per source.
    let expected = match controller.provider {
        DeliveryProvider::Argo => controller.sources.len(),
        DeliveryProvider::Flux => 1,
    };
    (expected > 0 && found.len() == expected).then_some(found)
}

pub(super) fn compare(left: Named, right: Named) -> Statement {
    if matches!(left.read, SideRead::Loading) || matches!(right.read, SideRead::Loading) {
        return Statement::new("Revisions are compared once both copies are read.".into());
    }
    let (a, b) = (sole_controller(left), sole_controller(right));
    let of =
        |side: &Result<&DeliveryController, String>| side.as_ref().ok().and_then(|c| sources(c));
    let (left_sources, right_sources) = (of(&a), of(&b));
    let described: Vec<_> = [(left.name, &left_sources), (right.name, &right_sources)]
        .into_iter()
        .filter_map(|(name, sources)| Some(describe(name, sources.as_ref()?)))
        .collect();
    let unknown = |why: String| Statement {
        headline: NOT_BEHIND.into(),
        lines: std::iter::once(format!(
            "It is unknown whether both follow the same source: {why}."
        ))
        .chain(described.clone())
        .collect(),
    };
    let (a, b) = match (a, b) {
        (Ok(a), Ok(b)) => (a, b),
        (a, b) => {
            let reasons: Vec<_> = [a.err(), b.err()].into_iter().flatten().collect();
            return unknown(reasons.join(", and "));
        }
    };
    let (Some(ours), Some(theirs)) = (&left_sources, &right_sources) else {
        let names: Vec<_> = [
            (left.name, left_sources.is_none()),
            (right.name, right_sources.is_none()),
        ]
        .into_iter()
        .filter_map(|(name, unread)| unread.then_some(name))
        .collect();
        return unknown(format!(
            "the source of {} could not be read",
            names.join(" and ")
        ));
    };
    let pairs = || ours.iter().zip(theirs);
    let same_address = ours.len() == theirs.len()
        && pairs().all(|(a, b)| trim_address(&a.label) == trim_address(&b.label));
    if !same_address {
        let keys: Vec<_> = ours.iter().flat_map(address_keys).collect();
        if theirs
            .iter()
            .flat_map(address_keys)
            .any(|key| keys.contains(&key))
        {
            return unknown("their sources overlap but are not identical".into());
        }
        return Statement {
            headline: format!("The sources differ. {NOT_BEHIND}"),
            lines: described,
        };
    }
    if ours
        .iter()
        .chain(theirs)
        .any(|source| source.target.is_none())
    {
        return unknown("a source does not say which revision it follows".into());
    }
    if pairs().any(|(a, b)| a.target != b.target) {
        return Statement {
            headline: format!(
                "Both use the same source but follow different targets. {NOT_BEHIND}"
            ),
            lines: described,
        };
    }
    let selectors = pairs()
        .filter_map(|(a, b)| a.selector.as_ref().zip(b.selector.as_ref()))
        .find(|(ours, theirs)| ours != theirs);
    if let Some((ours, theirs)) = selectors {
        let chosen = format!(
            "The target is a {ours} in {} and a {theirs} in {}.",
            left.name, right.name
        );
        return Statement {
            headline: format!(
                "Both use the same source but follow different targets. {NOT_BEHIND}"
            ),
            lines: std::iter::once(chosen).chain(described).collect(),
        };
    }
    let mut lines = vec![format!(
        "Both follow {}.",
        ours.iter()
            .map(|source| format!(
                "{} at {}",
                source.label,
                source.target.as_deref().unwrap_or_default()
            ))
            .collect::<Vec<_>>()
            .join(" and ")
    )];
    if pairs().any(|(a, b)| a.path != b.path) {
        let paths = |sources: &[Source]| {
            sources
                .iter()
                .map(|source| source.path.as_deref().unwrap_or("the root"))
                .collect::<Vec<_>>()
                .join(" and ")
        };
        lines.push(format!(
            "Their paths differ: {} in {}, {} in {}.",
            paths(ours),
            left.name,
            paths(theirs),
            right.name
        ));
    }
    order((left.name, a), (right.name, b), lines)
}

/// Orders two controllers that follow one source. Commits have no order of their own, so only an
/// available revision that one side applied and the other did not proves a lag.
fn order(
    (left_name, left): (&str, &DeliveryController),
    (right_name, right): (&str, &DeliveryController),
    follows: Vec<String>,
) -> Statement {
    let applied = |controller| revisions(controller, DeliveryRevisionRole::Applied);
    let available = |controller| revisions(controller, DeliveryRevisionRole::Available);
    let short = |values: &[&str]| {
        values
            .iter()
            .map(|value| short_hashes(value))
            .collect::<Vec<_>>()
            .join(" and ")
    };
    let statement = |headline: String, first: Option<String>| Statement {
        headline,
        lines: first.into_iter().chain(follows.clone()).collect(),
    };
    let (Some(left_applied), Some(right_applied)) = (applied(left), applied(right)) else {
        let names = |earlier: bool| {
            let names: Vec<_> = [(left_name, left), (right_name, right)]
                .into_iter()
                .filter(|(_, side)| {
                    applied(side).is_none()
                        && reported(side, DeliveryRevisionRole::Applied).is_some() == earlier
                })
                .map(|(name, _)| name)
                .collect();
            (!names.is_empty()).then(|| names.join(" and "))
        };
        let missing = names(false)
            .map(|names| format!("No complete applied revision is reported for {names}."));
        let earlier = names(true)
            .map(|names| format!("The applied revision of {names} may be from an earlier source."));
        return Statement {
            headline: NOT_BEHIND.into(),
            lines: missing.into_iter().chain(earlier).chain(follows).collect(),
        };
    };
    if left_applied == right_applied {
        return statement(format!("Both last applied {}.", short(&left_applied)), None);
    }
    // Argo CD does not sync a commit that changes nothing in the Application, so a delivered one
    // can have an available revision that it never applied.
    let waits = |controller: &DeliveryController| {
        controller.provider != DeliveryProvider::Argo
            || controller.state != DeliveryState::Delivered
    };
    let left_matches = available(left).as_ref() == Some(&right_applied);
    let right_matches = available(right).as_ref() == Some(&left_applied);
    let left_behind = left_matches && waits(left);
    let right_behind = right_matches && waits(right);
    if left_matches != right_matches && !left_behind && !right_behind {
        let (settled, other, revision) = if left_matches {
            (left_name, right_name, &right_applied)
        } else {
            (right_name, left_name, &left_applied)
        };
        return statement(
            NOT_BEHIND.into(),
            Some(format!(
                "{other} applied {}. Argo CD found nothing to sync at it in {settled}.",
                short(revision)
            )),
        );
    }
    let (behind, ahead, revision) = match (left_behind, right_behind) {
        (true, false) => (left_name, right_name, right_applied),
        (false, true) => (right_name, left_name, left_applied),
        _ => {
            return statement(
                NOT_BEHIND.into(),
                Some(
                    "The applied revisions differ, but the evidence does not show which is newer."
                        .into(),
                ),
            );
        }
    };
    statement(
        format!("{behind} is behind {ahead}."),
        Some(format!(
            "{ahead} applied {}. It is available to {behind} but not applied there.",
            short(&revision)
        )),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(label: &str) -> Source {
        Source {
            label: label.into(),
            path: None,
            target: None,
            selector: None,
        }
    }

    #[test]
    fn one_repository_over_another_transport_shares_an_address_key() {
        let https = address_keys(&source("https://git.example.test/shop/deploy.git"));
        for label in [
            "ssh://git@git.example.test:22/shop/deploy",
            "git@git.example.test:shop/deploy.git",
            "https://Git.example.test/shop/deploy/",
        ] {
            assert_eq!(address_keys(&source(label)), https, "{label}");
        }
        assert_ne!(
            address_keys(&source("https://git.example.test/shop/other.git")),
            https
        );
        // Argo CD names an OCI chart apart from its registry, and Flux puts it in the URL.
        let chart = address_keys(&source("ghcr.example.test/charts (chart redis)"));
        assert!(chart.contains(&address_keys(&source("oci://ghcr.example.test/charts/redis"))[0]));
    }

    #[test]
    fn a_commit_has_one_key_for_both_providers() {
        let commit = "82ca371d5e6f70819a2b3c4d5e6f708192a3b4c5";
        for value in [
            commit.to_owned(),
            format!("main@sha1:{commit}"),
            format!("feature/x/{commit}"),
        ] {
            assert_eq!(revision_key(&value), commit);
        }
        assert_eq!(revision_key("1.4.2"), "1.4.2");
    }
}
