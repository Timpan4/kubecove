//! Receivers, Alerts and Providers with the objects they name.
//!
//! Webhook paths, Provider addresses and Secret names never enter the trace.
use super::{FluxObject, Reader, fact, group_of, refused, traced, unread};
use crate::models::{
    AppError, DeliveryGapReason, DeliveryStatusFact, FluxAutomationTrace, FluxTraceObject,
    FluxTraceRole,
};
use serde_json::Value;

const MAX_REFERENCES: usize = 20;

const NO_DELIVERY_PROOF: &str = "A Ready Provider, or a Provider without conditions, does not show that a message was delivered. Flux does not record deliveries in its API.";

pub(super) async fn follow(
    reader: &Reader<'_>,
    opened: FluxObject<'static>,
    trace: &mut FluxAutomationTrace,
) -> Result<(), AppError> {
    match opened.reference.kind.as_str() {
        "Receiver" => {
            trace.notification.push(receiver(&opened));
            references(
                reader,
                &opened,
                "/spec/resources",
                FluxTraceRole::Requested,
                trace,
            )
            .await?;
            trace.notes.push(
                "The conditions belong to the requested objects. Flux does not record whether a webhook call reached this Receiver.".into(),
            );
            trace.notes.push(
                "The webhook path is hidden, because it is part of what authorizes a call.".into(),
            );
        }
        "Alert" => {
            trace.notification.push(alert(&opened));
            references(
                reader,
                &opened,
                "/spec/eventSources",
                FluxTraceRole::EventSource,
                trace,
            )
            .await?;
            if let Some(name) = opened.text("/spec/providerRef/name") {
                let reference = reader.reference("Provider", opened.namespace(), name);
                match reader.get(&reference).await? {
                    Ok(found) => trace.notification.push(provider(&found)),
                    Err(gap) => trace.gaps.push(gap),
                }
            }
            trace.notes.push(NO_DELIVERY_PROOF.into());
        }
        _ => {
            trace.notification.push(provider(&opened));
            match reader.list("Alert", opened.namespace(), None).await? {
                Ok((alerts, truncated)) => {
                    let using: Vec<_> = alerts
                        .iter()
                        .filter(|alert| {
                            alert.text("/spec/providerRef/name")
                                == Some(opened.reference.name.as_str())
                        })
                        .collect();
                    trace
                        .notification
                        .extend(using.iter().take(MAX_REFERENCES).map(|found| alert(found)));
                    if truncated || using.len() > MAX_REFERENCES {
                        trace.gaps.push(unread(
                            DeliveryGapReason::Truncated,
                            format!("Not every Alert that uses {} is shown.", opened.title()),
                            &opened.reference,
                        ));
                    }
                }
                Err(gap) => trace.gaps.push(gap),
            }
            trace.notes.push(NO_DELIVERY_PROOF.into());
            trace
                .notes
                .push("The address is hidden, because it can hold a token.".into());
        }
    }
    Ok(())
}

/// Follows a list of `kind`, `name` and `namespace` references.
async fn references(
    reader: &Reader<'_>,
    from: &FluxObject<'_>,
    pointer: &str,
    role: FluxTraceRole,
    trace: &mut FluxAutomationTrace,
) -> Result<(), AppError> {
    let declared = from
        .data
        .pointer(pointer)
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    if declared.len() > MAX_REFERENCES {
        trace.gaps.push(unread(
            DeliveryGapReason::Truncated,
            format!(
                "Followed {MAX_REFERENCES} of {} references.",
                declared.len()
            ),
            &from.reference,
        ));
    }
    let mut crosses = false;
    for reference in declared.iter().take(MAX_REFERENCES) {
        let (Some(kind), Some(name)) = (reference["kind"].as_str(), reference["name"].as_str())
        else {
            continue;
        };
        let namespace = reference["namespace"]
            .as_str()
            .filter(|namespace| !namespace.is_empty())
            .unwrap_or(from.namespace());
        let object = reader.reference(kind, namespace, name);
        if namespace != from.namespace() {
            if refused(from) {
                trace.gaps.push(unread(
                    DeliveryGapReason::Denied,
                    format!(
                        "Flux refuses the reference from {} to {kind} {namespace}/{name} in another namespace.",
                        from.title()
                    ),
                    &object,
                ));
                continue;
            }
            crosses = true;
        }
        let group = reference["apiVersion"]
            .as_str()
            .and_then(|version| version.split_once('/'))
            .map(|(group, _)| group);
        if group_of(kind).is_none() || group.is_some_and(|group| group_of(kind) != Some(group)) {
            trace.gaps.push(unread(
                DeliveryGapReason::Unavailable,
                format!("KubeCove does not follow {kind} {namespace}/{name}."),
                &object,
            ));
            continue;
        }
        if name != "*" {
            match reader.get(&object).await? {
                Ok(found) => trace.notification.push(target(role, &found)),
                Err(gap) => trace.gaps.push(gap),
            }
            continue;
        }
        let labels = labels(&reference["matchLabels"]);
        match reader.list(kind, namespace, labels.as_deref()).await? {
            Ok((objects, truncated)) => {
                if truncated || objects.len() > MAX_REFERENCES {
                    trace.gaps.push(unread(
                        DeliveryGapReason::Truncated,
                        format!("Only the first {MAX_REFERENCES} matching {kind} objects in {namespace} are shown."),
                        &object,
                    ));
                }
                // A filtered page can be empty while a later one has a match.
                if objects.is_empty() && !truncated {
                    trace.gaps.push(unread(
                        DeliveryGapReason::Missing,
                        format!("No {kind} in {namespace} matches."),
                        &object,
                    ));
                }
                trace.notification.extend(
                    objects
                        .iter()
                        .take(MAX_REFERENCES)
                        .map(|found| target(role, found)),
                );
            }
            Err(gap) => trace.gaps.push(gap),
        }
    }
    if crosses {
        trace.notes.push(
            "notification-controller can be set to ignore references to other namespaces, and does not report that here.".into(),
        );
    }
    Ok(())
}

fn labels(value: &Value) -> Option<String> {
    let labels: Vec<String> = value
        .as_object()?
        .iter()
        .filter_map(|(key, value)| Some(format!("{key}={}", value.as_str()?)))
        .collect();
    (!labels.is_empty()).then(|| labels.join(","))
}

fn target(role: FluxTraceRole, object: &FluxObject) -> FluxTraceObject {
    let facts = [
        ("Applied revision", "status.lastAppliedRevision"),
        ("Artifact revision", "status.artifact.revision"),
    ]
    .into_iter()
    .filter_map(|(label, field)| {
        let value = object.text(&format!("/{}", field.replace('.', "/")))?;
        Some(fact(label, value, object.reported(field)))
    })
    .collect();
    traced(role, object, facts)
}

fn receiver(object: &FluxObject) -> FluxTraceObject {
    let events: Vec<&str> = object
        .data
        .pointer("/spec/events")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let mut facts = vec![
        fact(
            "Type",
            object.text("/spec/type").unwrap_or("Not reported"),
            object.declared("spec.type"),
        ),
        fact(
            "Events",
            if events.is_empty() {
                "All".to_string()
            } else {
                events.join(", ")
            },
            object.declared("spec.events"),
        ),
    ];
    let filtered = object
        .data
        .pointer("/spec/resources")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .any(|resource| {
            resource["filter"]
                .as_str()
                .is_some_and(|text| !text.is_empty())
        });
    if filtered || object.text("/spec/resourceFilter").is_some() {
        facts.push(DeliveryStatusFact {
            message: Some("KubeCove does not evaluate it, so fewer objects may match.".into()),
            ..fact(
                "Resource filter",
                "Set",
                object.declared("spec.resourceFilter"),
            )
        });
    }
    traced(FluxTraceRole::Receiver, object, facts)
}

fn alert(object: &FluxObject) -> FluxTraceObject {
    let facts = vec![fact(
        "Severity",
        object.text("/spec/eventSeverity").unwrap_or("info"),
        object.declared("spec.eventSeverity"),
    )];
    traced(FluxTraceRole::Alert, object, facts)
}

fn provider(object: &FluxObject) -> FluxTraceObject {
    let facts = vec![fact(
        "Type",
        object.text("/spec/type").unwrap_or("Not reported"),
        object.declared("spec.type"),
    )];
    traced(FluxTraceRole::Provider, object, facts)
}
