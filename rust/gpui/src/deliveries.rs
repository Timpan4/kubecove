//! The cross-context delivery list, as `src/features/gitops/delivery-list.ts`: what each context's
//! finite GitOps lists report, what could not be read, and the rows in display order.
//!
//! The web model's header names the failure modes this must not have. Both use the same wording.

use crate::gitops::GitOpsInventory;
use crate::gitops_surface::Selection;
use crate::ui::Tone;
use chrono::{DateTime, Utc};
use kubecove_lib::models::{
    AppError, ArgoApplicationSummary, DeliveryListFacts, DeliveryListOwner, DeliveryProblem,
    FluxResourceSummary, ResourceSummary,
};
use std::borrow::Cow;
use std::sync::Arc;

pub const ROW_LIMIT: usize = 500;
pub const APPLICATIONS: &str = "Applications";
/// The primary context's inventory reports one error for all its lists.
const INVENTORY: &str = "GitOps lists";
/// The Flux kinds that deliver something, with the label of their list.
pub const FLUX_LISTS: [(&str, &str); 2] = [
    ("Kustomization", "Kustomizations"),
    ("HelmRelease", "HelmReleases"),
];

const PROBLEMS: [DeliveryProblem; 6] = [
    DeliveryProblem::Failed,
    DeliveryProblem::Blocked,
    DeliveryProblem::Unverified,
    DeliveryProblem::Held,
    DeliveryProblem::InProgress,
    DeliveryProblem::NoneReported,
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Grouping {
    #[default]
    Problem,
    Context,
    Owner,
}

impl Grouping {
    pub const ALL: [(Self, &str); 3] = [
        (Self::Problem, "Problem"),
        (Self::Context, "Context"),
        (Self::Owner, "Owner"),
    ];
}

#[derive(Clone, Debug)]
pub struct Row {
    pub context: String,
    pub resource: ResourceSummary,
    pub facts: DeliveryListFacts,
}

impl Row {
    pub fn new(context: &str, selection: Selection<'_>) -> Self {
        let (uid, facts) = match selection {
            Selection::App(app) => (
                &app.uid,
                app.delivery.clone().map(|facts| with_row(facts, app)),
            ),
            Selection::Flux(item) => (&item.uid, item.delivery.clone()),
            _ => (&None, None),
        };
        let mut resource = selection.resource();
        context.clone_into(&mut resource.cluster);
        resource.uid.clone_from(uid);
        Self {
            context: context.to_owned(),
            resource,
            facts: facts.unwrap_or_else(unreported),
        }
    }

    pub fn uid(&self) -> &str {
        self.resource.uid.as_deref().unwrap_or("not reported")
    }

    pub fn namespace(&self) -> &str {
        self.resource.namespace.as_deref().unwrap_or("no namespace")
    }

    fn owner(&self) -> String {
        self.facts.owner.as_ref().map_or_else(
            || "No owner reported".to_owned(),
            |owner| match &owner.namespace {
                Some(namespace) => format!("{} {namespace}/{}", owner.kind, owner.name),
                None => format!("{} {}", owner.kind, owner.name),
            },
        )
    }

    fn group(&self, grouping: Grouping) -> String {
        match grouping {
            Grouping::Problem => problem_style(self.facts.problem).0.to_owned(),
            Grouping::Context => self.context.clone(),
            Grouping::Owner => format!("{} on {}", self.owner(), self.context),
        }
    }

    /// `deliveryFacts`.
    pub fn facts(&self) -> [(&'static str, &str); 5] {
        // Argo CD reports its last sync operation, not whether the app is ready.
        let (readiness, suspension) = if self.resource.kind == "Application" {
            ("Last sync operation", "Automated sync")
        } else {
            ("Readiness", "Suspension")
        };
        [
            ("Sync", shown(&self.facts.sync)),
            (readiness, &self.facts.readiness),
            (suspension, &self.facts.suspension),
            ("Freshness", &self.facts.freshness),
            ("Workload health", shown(&self.facts.workload_health)),
        ]
    }

    /// `deliveryRowLabel`.
    pub fn label(&self) -> String {
        let mut parts = vec![
            format!(
                "Open {} {} in {} on {}",
                self.resource.kind,
                self.resource.name,
                self.namespace(),
                self.context
            ),
            format!("UID {}", self.uid()),
            problem_style(self.facts.problem).0.to_owned(),
            self.facts.reason.to_string(),
        ];
        parts.extend(
            self.facts()
                .map(|(label, value)| format!("{label}: {value}")),
        );
        parts.join(" · ")
    }
}

/// `argoFacts`: the facts an Application's own row has, which its delivery facts leave out.
fn with_row(mut facts: DeliveryListFacts, app: &ArgoApplicationSummary) -> DeliveryListFacts {
    let reported = |text: &Option<String>| text.clone().filter(|text| !text.trim().is_empty());
    facts.sync = reported(&app.sync_status).map(Into::into);
    facts.workload_health = reported(&app.health_status).map(Into::into);
    // Argo CD puts an Application without a project in the default one.
    facts.owner = Some(DeliveryListOwner {
        kind: "AppProject".into(),
        namespace: None,
        name: reported(&app.project).unwrap_or_else(|| "default".into()),
    });
    facts
}

fn shown<'a>(fact: &'a Option<Cow<'static, str>>) -> &'a str {
    fact.as_deref().unwrap_or("Not reported")
}

/// `NO_FACTS`: an older server lists the object without delivery facts.
fn unreported() -> DeliveryListFacts {
    let missing = || "Not reported".into();
    DeliveryListFacts {
        problem: DeliveryProblem::Unverified,
        reason: "This server does not report delivery facts in its lists. Open the object for its delivery trace.".into(),
        sync: None,
        readiness: missing(),
        suspension: missing(),
        freshness: missing(),
        workload_health: None,
        reported_at: None,
        owner: None,
    }
}

/// The badge of a problem. `None` is the web's sky `info` tone, which marks an intended state.
pub fn problem_style(problem: DeliveryProblem) -> (&'static str, Option<Tone>) {
    match problem {
        DeliveryProblem::Failed => ("Failed", Some(Tone::Error)),
        DeliveryProblem::Blocked => ("Blocked", Some(Tone::Warning)),
        DeliveryProblem::Unverified => ("Unverified", Some(Tone::Neutral)),
        DeliveryProblem::Held => ("Held", None),
        DeliveryProblem::InProgress => ("In progress", None),
        DeliveryProblem::NoneReported => ("No problem reported", Some(Tone::Neutral)),
    }
}

/// One finite read. A failed one can keep the rows of an earlier read.
#[derive(Clone, Debug)]
pub struct ListRead {
    pub label: &'static str,
    pub rows: Vec<Row>,
    pub error: Option<AppError>,
    pub read_at: Option<DateTime<Utc>>,
}

impl ListRead {
    fn failed(label: &'static str, error: AppError) -> Self {
        Self {
            label,
            rows: Vec::new(),
            error: Some(error),
            read_at: None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ContextDeliveries {
    pub reads: Vec<ListRead>,
    /// Providers whose detection found no installed API.
    pub absent: Vec<&'static str>,
}

/// The results of one context's reads. `Ok(None)` means the provider is not installed.
pub struct Lists {
    pub applications: Result<Option<Result<Vec<ArgoApplicationSummary>, AppError>>, AppError>,
    pub flux: Result<Option<Vec<FluxList>>, AppError>,
}
/// One of [`FLUX_LISTS`] by its label.
pub type FluxList = (&'static str, Result<Vec<FluxResourceSummary>, AppError>);

impl ContextDeliveries {
    pub fn new(context: &str, lists: Lists, now: DateTime<Utc>) -> Self {
        let listed = |label, list: Result<Vec<Row>, AppError>| match list {
            Ok(rows) => ListRead {
                label,
                rows,
                error: None,
                read_at: Some(now),
            },
            Err(error) => ListRead::failed(label, error),
        };
        let mut deliveries = Self::default();
        match lists.applications {
            Ok(Some(list)) => {
                let list = list.map(|apps| {
                    let rows = apps.iter();
                    rows.map(|app| Row::new(context, Selection::App(app)))
                        .collect()
                });
                deliveries.reads.push(listed(APPLICATIONS, list));
            }
            Ok(None) => deliveries.absent.push("Argo CD"),
            Err(error) => deliveries
                .reads
                .push(ListRead::failed("Argo CD detection", error)),
        }
        match lists.flux {
            Ok(Some(lists)) => deliveries
                .reads
                .extend(lists.into_iter().map(|(label, list)| {
                    let list = list.map(|items| {
                        let rows = items.iter();
                        rows.map(|item| Row::new(context, Selection::Flux(item)))
                            .collect()
                    });
                    listed(label, list)
                })),
            Ok(None) => deliveries.absent.push("Flux"),
            Err(error) => deliveries
                .reads
                .push(ListRead::failed("Flux detection", error)),
        }
        deliveries
    }

    /// The rows of the GitOps page's own inventory, so the primary context is not read twice.
    /// `error` is a failed refresh, or a failed first read when there is no inventory.
    pub fn from_inventory(
        context: &str,
        inventory: Option<&GitOpsInventory>,
        error: Option<&AppError>,
        read_at: Option<DateTime<Utc>>,
    ) -> Self {
        let mut deliveries = Self::default();
        let Some(inventory) = inventory else {
            let failed = |error: &AppError| ListRead::failed(INVENTORY, error.clone());
            deliveries.reads.extend(error.map(failed));
            return deliveries;
        };
        // A failed refresh keeps the whole earlier inventory, so every row is from before it.
        let mut rows = Vec::new();
        rows.extend(
            inventory
                .argo
                .iter()
                .flatten()
                .map(|app| Row::new(context, Selection::App(app))),
        );
        rows.extend(
            inventory
                .flux
                .iter()
                .flatten()
                .filter(|item| {
                    FLUX_LISTS
                        .iter()
                        .any(|(kind, _)| *kind == item.resource_kind.kind)
                })
                .map(|item| Row::new(context, Selection::Flux(item))),
        );
        deliveries.reads.push(ListRead {
            label: INVENTORY,
            rows,
            error: error.cloned(),
            read_at,
        });
        match &inventory.list_error {
            // The failed list can be a detection, so a missing provider is not known to be absent.
            Some(error) => deliveries
                .reads
                .push(ListRead::failed(INVENTORY, error.clone())),
            // Nor after a failed refresh, which kept the earlier answer.
            None if error.is_some() => {}
            None => {
                if inventory.argo.is_none() {
                    deliveries.absent.push("Argo CD");
                }
                if inventory.flux.is_none() {
                    deliveries.absent.push("Flux");
                }
            }
        }
        deliveries
    }

    /// Keeps the rows `earlier` read where this refresh failed.
    pub fn keep_earlier(mut self, earlier: Self) -> Self {
        for old in earlier.reads {
            if old.rows.is_empty() {
                continue;
            }
            let provider = if old.label == APPLICATIONS {
                "Argo CD detection"
            } else {
                "Flux detection"
            };
            if let Some(read) = self.reads.iter_mut().find(|read| read.label == old.label) {
                if read.error.is_some() {
                    read.rows = old.rows;
                    read.read_at = old.read_at;
                }
            } else if let Some(failed) = self.reads.iter().find(|read| read.label == provider) {
                // Detection failed, so its lists were not read again.
                let error = failed.error.clone();
                self.reads.push(ListRead { error, ..old });
            }
        }
        self
    }

    /// The first failed read, for the retry policy.
    pub fn error(&self) -> Option<AppError> {
        self.reads.iter().find_map(|read| read.error.clone())
    }

    fn rows(&self) -> impl Iterator<Item = Row> + '_ {
        self.reads.iter().flat_map(|read| {
            read.rows.iter().map(|row| {
                let mut row = row.clone();
                if read.error.is_some() {
                    row.facts.freshness =
                        format!("Earlier read, last refresh failed. {}", row.facts.freshness)
                            .into();
                }
                row
            })
        })
    }
}

/// A context and its settled reads, or `None` while its first read runs.
pub type Context = (String, Option<Arc<ContextDeliveries>>);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Coverage {
    pub context: String,
    pub summary: String,
    pub gaps: Vec<String>,
    pub reading: bool,
    pub read_at: Option<DateTime<Utc>>,
}

fn count(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

/// `contextCoverage`.
pub fn coverage((context, deliveries): &Context) -> Coverage {
    let Some(deliveries) = deliveries else {
        return Coverage {
            context: context.clone(),
            summary: "still reading".into(),
            gaps: Vec::new(),
            reading: true,
            read_at: None,
        };
    };
    let rows = deliveries.reads.iter().map(|read| read.rows.len()).sum();
    let summary = match deliveries.absent.as_slice() {
        [] => count(rows, "delivery", "deliveries"),
        [provider] => format!(
            "{}, {provider} not found",
            count(rows, "delivery", "deliveries")
        ),
        _ => "Argo CD and Flux not found".into(),
    };
    let gaps = deliveries.reads.iter().filter_map(|read| {
        let error = read.error.as_ref()?;
        let earlier = if read.rows.is_empty() {
            String::new()
        } else {
            format!(" (showing {} from an earlier read)", read.rows.len())
        };
        Some(format!("{}: {}{earlier}", read.label, error.message))
    });
    Coverage {
        context: context.clone(),
        summary,
        gaps: gaps.collect(),
        reading: false,
        read_at: deliveries
            .reads
            .iter()
            .filter_map(|read| read.read_at)
            .min(),
    }
}

/// `coverageHeadline`: whether every context was read, and the line above the list.
pub fn headline(coverage: &[Coverage]) -> (bool, String) {
    let total = count(coverage.len(), "context", "contexts");
    let incomplete = coverage.iter().filter(|item| !item.gaps.is_empty()).count();
    let reading = coverage.iter().filter(|item| item.reading).count();
    let mut parts = Vec::new();
    if incomplete > 0 {
        parts.push(format!(
            "{incomplete} of {total} could not be read completely"
        ));
    }
    if reading > 0 {
        parts.push(format!("{reading} of {total} still loading"));
    }
    if parts.is_empty() {
        (true, format!("Read {total}."))
    } else {
        (false, format!("Incomplete list: {}.", parts.join(", ")))
    }
}

/// `deliveryRows`: problems first, then context order, namespace, name and kind.
pub fn rows(contexts: &[Context]) -> Vec<Row> {
    let mut rows: Vec<(usize, Row)> = contexts
        .iter()
        .enumerate()
        .filter_map(|(index, (_, deliveries))| Some((index, deliveries.as_ref()?)))
        .flat_map(|(index, deliveries)| deliveries.rows().map(move |row| (index, row)))
        .collect();
    let key = |(index, row): &(usize, Row)| (row.facts.problem, *index);
    rows.sort_by(|left, right| {
        let (a, b) = (&left.1.resource, &right.1.resource);
        key(left)
            .cmp(&key(right))
            .then_with(|| a.namespace.cmp(&b.namespace))
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.kind.cmp(&b.kind))
    });
    rows.into_iter().map(|(_, row)| row).collect()
}

fn problem_counts(rows: &[Row]) -> String {
    let counts = PROBLEMS.iter().filter_map(|problem| {
        let count = rows
            .iter()
            .filter(|row| row.facts.problem == *problem)
            .count();
        (count > 0).then(|| format!("{count} {}", problem_style(*problem).0))
    });
    counts.collect::<Vec<_>>().join(", ")
}

/// `deliveryTotals`.
pub fn totals(rows: &[Row]) -> String {
    let total = count(rows.len(), "delivery", "deliveries");
    if rows.is_empty() {
        total
    } else {
        format!("{total}: {}", problem_counts(rows))
    }
}

/// `cutNotice`: names every row the limit leaves out.
pub fn cut_notice(rows: &[Row]) -> Option<String> {
    let cut = rows.get(ROW_LIMIT..).filter(|cut| !cut.is_empty())?;
    Some(format!(
        "Showing the worst {ROW_LIMIT} of {} deliveries. Not shown: {}.",
        rows.len(),
        problem_counts(cut)
    ))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    Group {
        label: String,
        count: usize,
    },
    /// An index into the rows.
    Row(usize),
}

/// `deliveryEntries`: group headers and rows. Groups follow their worst row, contexts their order.
pub fn entries(rows: &[Row], grouping: Grouping, contexts: &[Context]) -> Vec<Entry> {
    let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
    let mut index = std::collections::HashMap::new();
    for (row, item) in rows.iter().take(ROW_LIMIT).enumerate() {
        let label = item.group(grouping);
        let group = *index.entry(label.clone()).or_insert_with(|| {
            groups.push((label, Vec::new()));
            groups.len() - 1
        });
        groups[group].1.push(row);
    }
    if grouping == Grouping::Context {
        groups.sort_by_key(|(label, _)| contexts.iter().position(|(context, _)| context == label));
    }
    groups
        .into_iter()
        .flat_map(|(label, rows)| {
            let header = Entry::Group {
                label,
                count: rows.len(),
            };
            std::iter::once(header).chain(rows.into_iter().map(Entry::Row))
        })
        .collect()
}

#[cfg(test)]
#[path = "deliveries_tests.rs"]
mod tests;
