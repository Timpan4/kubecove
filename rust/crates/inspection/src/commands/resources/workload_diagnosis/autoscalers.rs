//! `HorizontalPodAutoscalers` that target the diagnosed workload.
use super::{Reads, condition};
use crate::models::{
    AppError, AutoscalerMetric, AutoscalerStatus, DeliveryGapReason, DeliveryObjectRef,
};
use k8s_openapi::api::autoscaling::v2::{
    HorizontalPodAutoscaler, MetricSpec, MetricStatus, MetricTarget, MetricValueStatus,
};
use kube::api::ListParams;

const MAX_AUTOSCALERS: usize = 500;

fn group(api_version: &str) -> &str {
    api_version.split_once('/').map_or("", |(group, _)| group)
}

pub(crate) async fn targeting(
    reads: &mut Reads,
    workload: &DeliveryObjectRef,
) -> Result<Option<Vec<AutoscalerStatus>>, AppError> {
    // Kubernetes gives these no scale subresource, so nothing can target them.
    if matches!(
        workload.kind.as_str(),
        "DaemonSet" | "Job" | "CronJob" | "Node" | "Pod"
    ) {
        return Ok(None);
    }
    let what = "HorizontalPodAutoscalers";
    let api = reads.api::<HorizontalPodAutoscaler>();
    let list = reads
        .list::<_, HorizontalPodAutoscaler>(api, ListParams::default(), MAX_AUTOSCALERS, what)
        .await?;
    let Some(list) = list else {
        return Ok(None);
    };
    if !list.complete {
        reads.gap(
            DeliveryGapReason::Truncated,
            format!(
                "{what}: only {MAX_AUTOSCALERS} were read, so another may target the workload."
            ),
            None,
        );
    }
    let workload_group = workload.api_version.as_deref().map(group);
    let targets = |autoscaler: &HorizontalPodAutoscaler| {
        let target = &autoscaler.spec.scale_target_ref;
        target.kind == workload.kind
            && target.name == workload.name
            && target.api_version.as_deref().map(group) == workload_group
    };
    Ok(Some(
        list.items
            .into_iter()
            .filter(targets)
            .map(|autoscaler| status(reads, autoscaler))
            .collect(),
    ))
}

fn status(reads: &Reads, autoscaler: HorizontalPodAutoscaler) -> AutoscalerStatus {
    let name = autoscaler.metadata.name.as_deref().unwrap_or_default();
    let uid = autoscaler.metadata.uid.as_deref();
    let object = reads.reference("HorizontalPodAutoscaler", name, uid);
    let spec = autoscaler.spec;
    let status = autoscaler.status;
    let conditions = status
        .as_ref()
        .and_then(|status| status.conditions.as_ref());
    let measured = status
        .as_ref()
        .and_then(|status| status.current_metrics.as_deref())
        .unwrap_or_default();
    AutoscalerStatus {
        object,
        min: spec.min_replicas.unwrap_or(1),
        max: spec.max_replicas,
        current: status.as_ref().and_then(|status| status.current_replicas),
        desired: status.as_ref().map(|status| status.desired_replicas),
        conditions: conditions
            .into_iter()
            .flatten()
            .map(|item| {
                condition(
                    &item.type_,
                    &item.status,
                    item.reason.as_ref(),
                    item.message.as_ref(),
                    item.last_transition_time.as_ref(),
                )
            })
            .collect(),
        metrics: spec
            .metrics
            .iter()
            .flatten()
            .filter_map(|metric| {
                let (name, target) = declared(metric)?;
                let current = measured
                    .iter()
                    .filter_map(observed)
                    .find(|(observed, _)| *observed == name);
                Some(AutoscalerMetric {
                    measured: current.and_then(|(_, value)| measured_text(value)),
                    target: target_text(target),
                    name,
                })
            })
            .collect(),
    }
}

fn declared(metric: &MetricSpec) -> Option<(String, &MetricTarget)> {
    if let Some(source) = &metric.resource {
        return Some((source.name.clone(), &source.target));
    }
    if let Some(source) = &metric.container_resource {
        return Some((
            format!("{} of {}", source.name, source.container),
            &source.target,
        ));
    }
    if let Some(source) = &metric.pods {
        return Some((
            format!("Pods metric {}", source.metric.name),
            &source.target,
        ));
    }
    if let Some(source) = &metric.object {
        return Some((
            format!("Object metric {}", source.metric.name),
            &source.target,
        ));
    }
    let source = metric.external.as_ref()?;
    Some((
        format!("External metric {}", source.metric.name),
        &source.target,
    ))
}

fn observed(metric: &MetricStatus) -> Option<(String, &MetricValueStatus)> {
    if let Some(source) = &metric.resource {
        return Some((source.name.clone(), &source.current));
    }
    if let Some(source) = &metric.container_resource {
        return Some((
            format!("{} of {}", source.name, source.container),
            &source.current,
        ));
    }
    if let Some(source) = &metric.pods {
        return Some((
            format!("Pods metric {}", source.metric.name),
            &source.current,
        ));
    }
    if let Some(source) = &metric.object {
        return Some((
            format!("Object metric {}", source.metric.name),
            &source.current,
        ));
    }
    let source = metric.external.as_ref()?;
    Some((
        format!("External metric {}", source.metric.name),
        &source.current,
    ))
}

fn measured_text(value: &MetricValueStatus) -> Option<String> {
    if let Some(percent) = value.average_utilization {
        return Some(format!("{percent}% of requests"));
    }
    let average = value.average_value.as_ref();
    let average = average.map(|amount| format!("{} per Pod", amount.0));
    average.or_else(|| value.value.as_ref().map(|amount| amount.0.clone()))
}

fn target_text(target: &MetricTarget) -> Option<String> {
    if let Some(percent) = target.average_utilization {
        return Some(format!("{percent}% of requests"));
    }
    let average = target.average_value.as_ref();
    let average = average.map(|amount| format!("{} per Pod", amount.0));
    average.or_else(|| target.value.as_ref().map(|amount| amount.0.clone()))
}
