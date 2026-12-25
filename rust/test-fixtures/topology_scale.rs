//! 5,000 workloads for the topology groups, shared by the GPUI fixture and the benchmarks.
//! `src/lib/tauri-dev-mock-topology-scale.ts` builds the same resources for the web.
//! The including module brings `models` into scope.

use super::models::{ResourceTopology, resolve_topology_workloads};
use serde_json::{Value, json};

pub const WORKLOADS: usize = 5_000;
pub const NAMESPACES: usize = 120;
/// Resources of every kind, the namespaces' shared `ConfigMaps` included.
pub const NODES: usize = 15_620;
pub const DENIED_NAMESPACE: &str = "tenant-007";

pub fn namespace(app: usize) -> String {
    format!("tenant-{:03}", app % NAMESPACES)
}

fn node_id(cluster: &str, api_version: &str, kind: &str, namespace: &str, name: &str) -> String {
    format!("{cluster}:{api_version}:{kind}:{namespace}:{name}")
}

struct Object<'a> {
    kind: &'a str,
    api_version: &'a str,
    namespace: &'a str,
    name: String,
    needs_attention: bool,
    ready: Option<&'a str>,
    owner: Option<String>,
    references: Vec<Value>,
}

impl<'a> Object<'a> {
    fn new(kind: &'a str, namespace: &'a str, name: String) -> Self {
        let is_workload = matches!(kind, "Deployment" | "ReplicaSet");
        Self {
            kind,
            api_version: if is_workload { "apps/v1" } else { "v1" },
            namespace,
            name,
            needs_attention: false,
            ready: None,
            owner: None,
            references: Vec::new(),
        }
    }

    fn id(&self, cluster: &str) -> String {
        node_id(
            cluster,
            self.api_version,
            self.kind,
            self.namespace,
            &self.name,
        )
    }

    fn node(self, cluster: &str) -> Value {
        let status = match self.kind {
            "ConfigMap" => None,
            _ if self.needs_attention => Some("Pending"),
            _ => Some("Running"),
        };
        let health = if self.needs_attention {
            "attention"
        } else {
            "healthy"
        };
        json!({
            "id": self.id(cluster), "kind": self.kind, "name": self.name,
            "namespace": self.namespace, "status": status, "health": health,
            "selectable": true, "references": self.references,
            "summary": {
                "kind": self.kind, "cluster": cluster, "name": self.name,
                "namespace": self.namespace, "apiVersion": self.api_version, "age": "23d",
                "createdAt": "2026-06-01T00:00:00Z", "health": health, "status": status,
                "ready": self.ready, "ownerRef": self.owner,
                "restarts": (self.kind == "Pod").then_some(0),
            },
        })
    }
}

/// Each workload is a Deployment, its `ReplicaSet` and its Pod. Every tenth needs attention and
/// every tenth has its own `ConfigMap`. Each namespace has one `ConfigMap` that all of its
/// workloads use.
pub fn scale_topology(cluster: &str, workloads: usize) -> ResourceTopology {
    let config = |namespace: &str| node_id(cluster, "v1", "ConfigMap", namespace, "shared-config");
    let owns = |source: &str, target: &str| {
        json!({"id": format!("{source}->{target}"), "source": source, "target": target,
               "relation": "owns"})
    };

    let mut nodes: Vec<Value> = (0..NAMESPACES.min(workloads))
        .map(|index| {
            Object::new("ConfigMap", &namespace(index), "shared-config".to_owned()).node(cluster)
        })
        .collect();
    let mut edges = Vec::with_capacity(workloads * 2);
    for app in 0..workloads {
        let namespace = namespace(app);
        let name = format!("app-{app:04}");
        let needs_attention = app % 10 == 0;

        let mut deployment = Object::new("Deployment", &namespace, name.clone());
        deployment.needs_attention = needs_attention;
        deployment.ready = Some(if needs_attention { "0/1" } else { "1/1" });
        deployment
            .references
            .push(json!({"target": config(&namespace), "usage": "environment"}));
        let mut replica_set = Object::new("ReplicaSet", &namespace, format!("{name}-rs"));
        replica_set.owner = Some(format!("Deployment/{name}"));
        let mut pod = Object::new("Pod", &namespace, format!("{name}-pod"));
        pod.needs_attention = needs_attention;
        pod.owner = Some(format!("ReplicaSet/{name}-rs"));
        let own_config =
            (app % 10 == 5).then(|| Object::new("ConfigMap", &namespace, format!("{name}-config")));
        if let Some(own_config) = &own_config {
            deployment
                .references
                .push(json!({"target": own_config.id(cluster), "usage": "files"}));
        }

        edges.push(owns(&deployment.id(cluster), &replica_set.id(cluster)));
        edges.push(owns(&replica_set.id(cluster), &pod.id(cluster)));
        nodes.extend([
            deployment.node(cluster),
            replica_set.node(cluster),
            pod.node(cluster),
        ]);
        nodes.extend(own_config.map(|own_config| own_config.node(cluster)));
    }

    let graph = json!({"nodes": nodes, "edges": edges, "warnings": []});
    let mut topology: ResourceTopology =
        serde_json::from_value(graph).expect("the scale fixture is a topology");
    topology.workloads = resolve_topology_workloads(&topology);
    topology
}
