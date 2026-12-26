//! What a target Kubernetes version changes for one context.
//!
//! Four facts stay apart: whether an API version is served, whether its kind is installed, how
//! many objects of the kind exist, and which objects show that a client used the version.

use super::api_objects::{self, Objects};
use super::api_table::{Change, LAST_MINOR, changes};
use super::reads::{Kind, Reader, coverage, gap, is_fatal};
use super::{minor_of, read_version, rfc3339, split_version, version_coverage};
use crate::models::{
    AppError, AppErrorKind, FleetApi, FleetApiChange, FleetApiReport, FleetApiServed, FleetArea,
    FleetCoverage, FleetCoverageState, FleetGap,
};
use chrono::Utc;
use kubecove_kube::commands::list_projection::bounded_join_all;
use std::collections::{BTreeMap, BTreeSet};

const MAX_DISCOVERY_READS: usize = 8;

/// The kinds that the API server serves in the groups of the table.
#[derive(Default)]
struct Discovery {
    /// By API version and kind.
    kinds: BTreeMap<(String, String), Kind>,
    /// API versions that are listed and did not answer.
    failed: BTreeSet<String>,
    /// Whether the list of groups was read.
    read: bool,
    gaps: Vec<FleetGap>,
}

impl Discovery {
    async fn read(reader: &Reader, groups: &BTreeSet<&str>) -> Result<Self, AppError> {
        let mut discovery = Self::default();
        let listed = match reader.client.list_api_groups().await {
            Ok(list) => list.groups,
            Err(error) => {
                discovery.refuse("get /apis".into(), &error.into())?;
                return Ok(discovery);
            }
        };
        discovery.read = true;
        let versions: Vec<(String, String, String)> = listed
            .into_iter()
            .filter(|group| groups.contains(group.name.as_str()))
            .flat_map(|group| {
                let name = group.name;
                group
                    .versions
                    .into_iter()
                    .map(move |own| (name.clone(), own.version, own.group_version))
            })
            .collect();
        let reads: Vec<_> = versions
            .iter()
            .map(|(_, _, group_version)| reader.client.list_api_group_resources(group_version))
            .collect();
        let answers = bounded_join_all(reads, MAX_DISCOVERY_READS).await;
        for ((group, version, group_version), answer) in versions.into_iter().zip(answers) {
            match answer.map_err(AppError::from) {
                Ok(list) => {
                    for own in list.resources {
                        // A name with a slash is a subresource.
                        if !own.name.contains('/') {
                            let kind =
                                Kind::new(&group, &version, &own.kind, &own.name, own.namespaced);
                            discovery
                                .kinds
                                .insert((group_version.clone(), own.kind), kind);
                        }
                    }
                }
                // The version was removed after the groups were listed.
                Err(error) if error.kind == AppErrorKind::NotFound => {}
                Err(error) => {
                    discovery.refuse(format!("get /apis/{group_version}"), &error)?;
                    discovery.failed.insert(group_version);
                }
            }
        }
        Ok(discovery)
    }

    fn refuse(&mut self, permission: String, error: &AppError) -> Result<(), AppError> {
        if is_fatal(error) {
            return Err(error.clone());
        }
        self.gaps
            .push(gap(FleetArea::Apis, permission, None, "", error));
        Ok(())
    }

    fn served(&self, change: &Change) -> FleetApiServed {
        let api_version = change.api_version();
        if !self.read || self.failed.contains(&api_version) {
            FleetApiServed::Unknown
        } else if self
            .kinds
            .contains_key(&(api_version, change.kind.to_owned()))
        {
            FleetApiServed::Served
        } else {
            FleetApiServed::NotServed
        }
    }

    /// The version to read objects of the kind through: the replacement, else any of its group.
    /// The API server converts, so each returns every object of the kind.
    fn readable(&self, change: &Change) -> Option<&Kind> {
        let replacement = change.replacement.and_then(|(group, version)| {
            self.kinds
                .get(&(format!("{group}/{version}"), change.kind.to_owned()))
        });
        replacement.or_else(|| {
            self.kinds
                .values()
                .find(|own| own.resource.group == change.group && own.resource.kind == change.kind)
        })
    }

    fn installed(&self, change: &Change) -> Option<bool> {
        if self.readable(change).is_some() {
            return Some(true);
        }
        let groups = [
            Some(change.group),
            change.replacement.map(|(group, _)| group),
        ];
        let unknown = self.failed.iter().any(|failed| {
            let group = failed.split('/').next();
            groups.iter().any(|own| own.is_some() && *own == group)
        });
        (self.read && !unknown).then_some(false)
    }

    fn coverage(&self) -> FleetCoverage {
        let state = match (self.read, self.failed.is_empty()) {
            (true, true) => FleetCoverageState::Complete,
            (true, false) => FleetCoverageState::Partial,
            (false, _) => FleetCoverageState::Unavailable,
        };
        FleetCoverage {
            area: FleetArea::Apis,
            state,
            known: self.read.then_some(self.kinds.len()),
        }
    }
}

pub(super) async fn report(
    reader: &Reader,
    target: Option<u16>,
) -> Result<FleetApiReport, AppError> {
    let (version, mut gaps) = split_version(read_version(&reader.client, &reader.cluster).await?);
    let current = version
        .as_ref()
        .and_then(|version| minor_of(&version.git_version));
    let target = target
        .or_else(|| current.map(|minor| minor + 1))
        .ok_or_else(|| {
            AppError::new(
                "Enter a target version, because this context did not report its own.",
                AppErrorKind::Validation,
            )
        })?;

    let changes: Vec<Change> = changes(target).collect();
    let groups: BTreeSet<&str> = changes
        .iter()
        .flat_map(|change| {
            [
                Some(change.group),
                change.replacement.map(|(group, _)| group),
            ]
        })
        .flatten()
        .collect();
    let discovery = Discovery::read(reader, &groups).await?;

    // Several old versions of a kind share one read of its objects.
    let mut wanted: BTreeMap<String, &Kind> = BTreeMap::new();
    for change in &changes {
        if (change.authored || discovery.served(change) == FleetApiServed::Served)
            && let Some(kind) = discovery.readable(change)
        {
            wanted.insert(key(kind), kind);
        }
    }
    let objects = api_objects::read(reader, wanted).await?;

    let mut apis: Vec<FleetApi> = changes
        .iter()
        .filter_map(|change| api(reader, &discovery, &objects, change, target))
        .collect();
    apis.sort_by(|left, right| {
        (left.change, &left.api_version, &left.kind).cmp(&(
            right.change,
            &right.api_version,
            &right.kind,
        ))
    });

    let objects_coverage = if !discovery.read {
        FleetCoverage {
            area: FleetArea::ApiObjects,
            state: FleetCoverageState::Unavailable,
            known: None,
        }
    } else if objects.is_empty() {
        FleetCoverage {
            area: FleetArea::ApiObjects,
            state: FleetCoverageState::Complete,
            known: Some(0),
        }
    } else {
        let lists: Vec<_> = objects
            .values()
            .map(|list| (list.state(), list.items.len()))
            .collect();
        coverage(FleetArea::ApiObjects, &lists)
    };
    let coverage = vec![
        version_coverage(version.as_ref()),
        discovery.coverage(),
        objects_coverage,
    ];
    gaps.extend(discovery.gaps);
    gaps.extend(objects.into_values().flat_map(|list| list.gaps));
    Ok(FleetApiReport {
        cluster: reader.cluster.clone(),
        read_at: rfc3339(Utc::now()),
        current_version: version,
        target_version: format!("1.{target}"),
        table_version: format!("1.{LAST_MINOR}"),
        apis,
        coverage,
        gaps,
    })
}

/// Names one served kind among the object lists.
fn key(kind: &Kind) -> String {
    format!("{} {}", kind.resource.api_version, kind.resource.kind)
}

/// `None` when the context neither serves the version nor shows a use of it.
fn api(
    reader: &Reader,
    discovery: &Discovery,
    objects: &BTreeMap<String, Objects>,
    change: &Change,
    target: u16,
) -> Option<FleetApi> {
    let api_version = change.api_version();
    let served = discovery.served(change);
    let list = discovery
        .readable(change)
        .and_then(|kind| Some((kind, objects.get(&key(kind))?)));
    let (evidence, evidence_objects) = list.map_or_else(Default::default, |(kind, list)| {
        api_objects::evidence(reader, kind, list, &api_version)
    });
    // Without the list of groups, every version of the table would be unknown.
    let listed = served != FleetApiServed::NotServed && discovery.read;
    if !listed && evidence_objects == 0 {
        return None;
    }
    let minor = |minor| format!("1.{minor}");
    Some(FleetApi {
        api_version,
        kind: change.kind.to_owned(),
        change: if change.removed.is_some_and(|removed| removed <= target) {
            FleetApiChange::Removed
        } else {
            FleetApiChange::Deprecated
        },
        deprecated_in: minor(change.deprecated),
        removed_in: change.removed.map(minor),
        replacement: change
            .replacement
            .map(|(group, version)| format!("{group}/{version}")),
        served,
        kind_installed: discovery.installed(change),
        stored_objects: list.and_then(|(_, list)| {
            let unread = list.state() == FleetCoverageState::Unavailable;
            (!unread).then_some(list.items.len())
        }),
        objects_complete: list.is_some_and(|(_, list)| list.complete()),
        evidence,
        evidence_objects,
    })
}
