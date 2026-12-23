//! Lists of a custom kind with the columns its served version declares.

use super::dynamic::{api_resource_from_discovered, dynamic_api};
use crate::commands::{ClusterAccess, ClusterLiveStore, helpers::list_params};
use crate::models::{AppError, AppErrorKind, DiscoveredResourceKind, PrinterUnavailable};
use k8s_openapi::apiextensions_apiserver::pkg::apis::apiextensions::v1::CustomResourceDefinition;
use kube::api::{Api, GetParams};
use kubecove_kube::commands::{
    dynamic_projection::dynamic_resource_row,
    list_projection::DynamicRow,
    live_store::ListedResources,
    printer_columns::{PrinterDefinitions, PrinterRow},
};
use std::{sync::Arc, time::Duration};

/// The rows wait no longer than this for a definition that is slower than they are.
const DEFINITION_WAIT: Duration = Duration::from_secs(3);

/// The rows of a custom kind, with a cell on each row for every column the
/// kind's version declares. When the definition or the fields it may read cannot be read, the
/// rows are the generic ones and say why.
pub(super) async fn dynamic_rows_with_columns(
    access: &ClusterAccess,
    live_store: &ClusterLiveStore,
    cluster_context: String,
    resource_kind: DiscoveredResourceKind,
    namespace: Option<String>,
) -> Result<ListedResources, AppError> {
    crate::commands::helpers::validate_namespace(namespace.as_deref())?;
    let api_resource = api_resource_from_discovered(&resource_kind)?;
    let list_client = access.list_client(&cluster_context).await?;
    let api = dynamic_api(
        list_client.client().clone(),
        &resource_kind,
        &api_resource,
        namespace.as_deref(),
    );

    let params = list_params();
    let body = list_client.list_body(&api, &params);
    let definitions = async {
        let read = declared_columns(access, live_store, &cluster_context, &resource_kind);
        tokio::time::timeout(DEFINITION_WAIT, read)
            .await
            .unwrap_or_else(|_| unavailable(PrinterUnavailable::TimedOut))
    };
    // A failed list does not wait for the definition.
    let definitions = async { Ok(definitions.await) };
    let (body, mut printer) = futures_util::try_join!(body, definitions)?;

    let row = |object, printer: &Option<Arc<PrinterDefinitions>>| {
        dynamic_resource_row(
            &cluster_context,
            &resource_kind,
            &object,
            printer.as_deref(),
        )
    };
    // The columns read fields that a generic row skips, and one of those may not
    // decode, such as JSON nested deeper than the parser allows.
    if printer.as_ref().is_some_and(|own| own.reads_values()) {
        if let Ok(list) = body.decode::<PrinterRow>() {
            let mut listed = ListedResources::from_list(list, |_, item| row(item.into(), &printer));
            listed.printer = printer;
            return Ok(listed);
        }
        printer = unavailable(PrinterUnavailable::Failed);
    }
    let list = body.decode::<DynamicRow>()?;
    let mut listed = ListedResources::from_list(list, |_, item| row(item.into(), &printer));
    listed.printer = printer;
    Ok(listed)
}

fn unavailable(reason: PrinterUnavailable) -> Option<Arc<PrinterDefinitions>> {
    Some(Arc::new(PrinterDefinitions::unavailable(reason)))
}

/// `None` when the kind declares no columns or has no definition.
async fn declared_columns(
    access: &ClusterAccess,
    live_store: &ClusterLiveStore,
    cluster_context: &str,
    resource_kind: &DiscoveredResourceKind,
) -> Option<Arc<PrinterDefinitions>> {
    // A CRD's group is a domain name. Kinds the API server builds in have no CRD.
    let is_built_in = !resource_kind.group.contains('.')
        || kubecove_kube::commands::builtin_kinds::builtin_kind(&resource_kind.kind)
            .is_some_and(|builtin| builtin.group == resource_kind.group);
    if is_built_in {
        return None;
    }

    let Ok(client) = access.read_client(cluster_context).await else {
        return unavailable(PrinterUnavailable::Failed);
    };
    let name = format!("{}.{}", resource_kind.plural, resource_kind.group);
    let version = resource_kind.version.clone();
    let read = move || async move {
        let api: Api<CustomResourceDefinition> = Api::all(client.clone());
        let mut request = kube::core::Request::new(api.resource_url())
            .get(&name, &GetParams::default())
            .map_err(kube::Error::BuildRequest)?;
        request.extensions_mut().insert("get");
        let text = match client.request_text(request).await.map_err(AppError::from) {
            Ok(text) => text,
            // Kept as an answer, so a denied definition is not asked for on every list.
            Err(error) if error.kind == AppErrorKind::Forbidden => {
                let denied = PrinterDefinitions::unavailable(PrinterUnavailable::Denied);
                return Ok(Some(denied));
            }
            // An aggregated API serves its kinds without a CRD.
            Err(error) if error.kind == AppErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        PrinterDefinitions::from_crd(&text, &version)
            .map_err(|error| AppError::new(error.to_string(), AppErrorKind::Serialization))
    };
    live_store
        .printer_definitions(access.source_key(), cluster_context, resource_kind, read)
        .await
        .unwrap_or_else(|_| unavailable(PrinterUnavailable::Failed))
}

#[cfg(test)]
#[path = "printer_tests.rs"]
mod tests;
