//! The delivery list reads of the workspace contexts besides the primary one, by mock mode.
use super::*;
use kubecove_gpui::deliveries::{ContextDeliveries, FLUX_LISTS, Lists};
use kubecove_lib::models::{ArgoApplicationSummary, FluxResourceSummary, VersionedList};

pub type Modes = HashMap<String, HashMap<String, ContextLists>>;

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextLists {
    argo_detected: bool,
    applications: Result<VersionedList<ArgoApplicationSummary>, AppError>,
    flux_detected: bool,
    flux: Vec<FluxResourceSummary>,
}

impl Fixture {
    pub(super) fn deliveries_fixture(&self, context: String) -> Read<ContextDeliveries> {
        let mode = self.delivery_list_mode.lock().unwrap().clone();
        let mode = if mode.is_empty() { "base" } else { &mode };
        let lists = self
            .delivery_lists
            .get(mode)
            .and_then(|contexts| contexts.get(&context))
            .cloned();
        Box::pin(async move {
            let lists = lists.ok_or_else(|| {
                AppError::new("No fixture delivery lists", AppErrorKind::NotFound)
            })?;
            let kinds = FLUX_LISTS.map(|(kind, label)| {
                let rows = lists.flux.iter();
                let rows = rows.filter(|item| item.resource_kind.kind == kind);
                (label, Ok(rows.cloned().collect()))
            });
            let lists = Lists {
                applications: Ok(lists
                    .argo_detected
                    .then(|| lists.applications.map(|list| list.items))),
                flux: Ok(lists.flux_detected.then(|| kinds.into())),
            };
            Ok(ContextDeliveries::new(&context, lists, chrono::Utc::now()))
        })
    }
}
