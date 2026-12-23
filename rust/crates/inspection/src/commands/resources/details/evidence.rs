//! Project display rows from the already normalized built-in document before YAML encoding.
//! Never forward entire subtrees, literal env values, probe payloads or binary data.
use crate::models::{ResourceContainerPort, ResourceDetailRow, ResourceDetailSection};
use serde_json::Value;

#[derive(Default)]
pub(super) struct Evidence {
    pub sections: Vec<ResourceDetailSection>,
    pub ports: Vec<ResourceContainerPort>,
}

fn row(label: impl Into<String>, value: impl Into<String>) -> ResourceDetailRow {
    ResourceDetailRow {
        label: label.into(),
        value: value.into(),
    }
}

fn items(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

pub(super) fn project(kind: &str, document: &Value) -> Evidence {
    let mut evidence = Evidence::default();
    match kind {
        "ConfigMap" => evidence.sections.push(config_map(document)),
        "Pod" => {
            let spec = &document["spec"];
            let status = &document["status"];
            let mut ips = items(&status["podIPs"])
                .filter_map(|entry| entry["ip"].as_str())
                .collect::<Vec<_>>();
            if ips.is_empty()
                && let Some(ip) = status["podIP"].as_str()
            {
                ips.push(ip);
            }
            evidence.sections.push(ResourceDetailSection {
                title: "Placement".into(),
                rows: vec![
                    row("Node", spec["nodeName"].as_str().unwrap_or("Unassigned")),
                    row(
                        "Pod IP",
                        if ips.is_empty() {
                            "Pending".into()
                        } else {
                            ips.join(", ")
                        },
                    ),
                ],
            });
            for (field, title) in [
                ("containers", "Container"),
                ("initContainers", "Init container"),
                ("ephemeralContainers", "Ephemeral container"),
            ] {
                for container in items(&spec[field]) {
                    // A completed init container still declares ports. Only a running
                    // init container (including a restartable sidecar) can serve them.
                    let suggest_ports = field != "initContainers"
                        || items(&status["initContainerStatuses"]).any(|entry| {
                            entry["name"] == container["name"]
                                && entry["state"]["running"].is_object()
                        });
                    evidence.sections.push(container_section(
                        container,
                        title,
                        suggest_ports.then_some(&mut evidence.ports),
                    ));
                }
            }
            if let Some(volumes) = spec["volumes"].as_array().filter(|v| !v.is_empty()) {
                evidence.sections.push(ResourceDetailSection {
                    title: "Volumes".into(),
                    rows: volumes
                        .iter()
                        .map(|volume| row(text(volume, "name"), volume_source(volume)))
                        .collect(),
                });
            }
        }
        _ => evidence
            .sections
            .extend(super::super::budget_inventory::sections(kind, document)),
    }
    evidence
}

fn container_section(
    container: &Value,
    title: &str,
    mut ports: Option<&mut Vec<ResourceContainerPort>>,
) -> ResourceDetailSection {
    let name = text(container, "name");
    let mut rows = vec![row(
        "Image",
        container["image"].as_str().unwrap_or("Not reported"),
    )];
    for entry in items(&container["ports"]) {
        let Some(port) = entry["containerPort"]
            .as_u64()
            .and_then(|n| u16::try_from(n).ok())
            .filter(|n| *n != 0)
        else {
            continue;
        };
        let protocol = entry["protocol"].as_str().unwrap_or("TCP");
        let port_name = entry["name"].as_str();
        let value = match port_name {
            Some(label) => format!("{label} · {port}/{protocol}"),
            None => format!("{port}/{protocol}"),
        };
        rows.push(row("Port", value));
        if let Some(ports) = ports.as_deref_mut() {
            ports.push(ResourceContainerPort {
                container: name.into(),
                port,
                name: port_name.map(str::to_owned),
                protocol: protocol.into(),
            });
        }
    }
    for (field, label) in [("requests", "Requests"), ("limits", "Limits")] {
        if let Some(resources) = container["resources"][field]
            .as_object()
            .filter(|r| !r.is_empty())
        {
            let values = resources
                .iter()
                .filter_map(|(name, quantity)| {
                    quantity.as_str().map(|amount| format!("{name} {amount}"))
                })
                .collect::<Vec<_>>();
            rows.push(row(label, values.join(", ")));
        }
    }
    for (field, label) in [
        ("readinessProbe", "Readiness"),
        ("livenessProbe", "Liveness"),
        ("startupProbe", "Startup"),
    ] {
        if let Some(probe) = container.get(field) {
            rows.push(row(label, probe_action(probe)));
        }
    }
    for variable in items(&container["env"]) {
        let source = variable
            .get("valueFrom")
            .map_or_else(|| "Literal".into(), env_source);
        rows.push(row(
            "Environment",
            format!("{} · {source}", text(variable, "name")),
        ));
    }
    for source in items(&container["envFrom"]) {
        let value = env_source(source);
        rows.push(row(
            "Environment from",
            match source["prefix"].as_str() {
                Some(prefix) => format!("{value} · prefix {prefix}"),
                None => value,
            },
        ));
    }
    ResourceDetailSection {
        title: format!("{title} · {name}"),
        rows,
    }
}

fn env_source(source: &Value) -> String {
    for (key, kind) in [
        ("configMapKeyRef", "ConfigMap"),
        ("configMapRef", "ConfigMap"),
        ("secretKeyRef", "Secret"),
        ("secretRef", "Secret"),
    ] {
        if let Some(reference) = source.get(key) {
            let name = text(reference, "name");
            return match reference["key"].as_str() {
                Some(key) => format!("{kind} {name}/{key}"),
                None => format!("{kind} {name}"),
            };
        }
    }
    if let Some(path) = source["fieldRef"]["fieldPath"].as_str() {
        return format!("Field {path}");
    }
    if let Some(resource) = source["resourceFieldRef"]["resource"].as_str() {
        return format!("Resource {resource}");
    }
    "Other source".into()
}

fn probe_action(probe: &Value) -> String {
    if probe.get("exec").is_some() {
        return "Exec".into();
    }
    for (key, kind) in [("httpGet", "HTTP"), ("tcpSocket", "TCP"), ("grpc", "gRPC")] {
        if let Some(action) = probe.get(key) {
            let kind = if key == "httpGet" && action["scheme"] == "HTTPS" {
                "HTTPS"
            } else {
                kind
            };
            return match &action["port"] {
                Value::Number(port) => format!("{kind} · {port}"),
                Value::String(port) => format!("{kind} · {port}"),
                _ => kind.into(),
            };
        }
    }
    "Other probe".into()
}

fn volume_source(volume: &Value) -> String {
    for (field, key, kind) in [
        ("configMap", "name", "ConfigMap"),
        ("secret", "secretName", "Secret"),
        ("persistentVolumeClaim", "claimName", "PVC"),
        ("csi", "driver", "CSI"),
    ] {
        if let Some(name) = volume[field][key].as_str() {
            return format!("{kind} {name}");
        }
    }
    volume
        .as_object()
        .and_then(|fields| fields.keys().find(|key| *key != "name"))
        .cloned()
        .unwrap_or_else(|| "Unknown".into())
}

fn config_map(document: &Value) -> ResourceDetailSection {
    const MAX_KEYS: usize = 100;
    let data = document["data"].as_object();
    let binary = document["binaryData"].as_object();
    let total = data.map_or(0, serde_json::Map::len) + binary.map_or(0, serde_json::Map::len);
    let mut rows = data
        .into_iter()
        .flatten()
        .map(|(key, value)| row(key, preview(key, value.as_str().unwrap_or_default())))
        .chain(
            binary
                .into_iter()
                .flatten()
                .map(|(key, _)| row(key, "Binary")),
        )
        .take(MAX_KEYS)
        .collect::<Vec<_>>();
    if total > MAX_KEYS {
        rows.push(row("More keys", (total - MAX_KEYS).to_string()));
    } else if total == 0 {
        rows.push(row("Keys", "None"));
    }
    ResourceDetailSection {
        title: "ConfigMap data".into(),
        rows,
    }
}

// A neutral-looking key can contain an opaque credential. Only preview recognized
// settings whose entire value belongs to a small, known vocabulary.
fn preview<'a>(key: &str, value: &'a str) -> &'a str {
    if key.len() > 32 || value.len() > 32 {
        return "REDACTED";
    }
    let key = key.to_ascii_lowercase().replace(['.', '-', '_'], "");
    let lower = value.to_ascii_lowercase();
    let safe = match key.as_str() {
        "loglevel" | "logginglevel" => matches!(
            lower.as_str(),
            "trace" | "debug" | "info" | "warn" | "warning" | "error" | "fatal" | "off"
        ),
        "logformat" => matches!(lower.as_str(), "json" | "text" | "plain"),
        "env" | "environment" | "appenv" | "nodeenv" => matches!(
            lower.as_str(),
            "dev" | "development" | "test" | "qa" | "staging" | "prod" | "production"
        ),
        "debug" | "enabled" | "metricsenabled" => {
            matches!(lower.as_str(), "true" | "false" | "on" | "off")
        }
        "port" | "httpport" | "httpsport" | "metricsport" => {
            value.len() <= 5
                && value.bytes().all(|b| b.is_ascii_digit())
                && value.parse::<u16>().is_ok()
        }
        _ => false,
    };
    if safe { value } else { "REDACTED" }
}
