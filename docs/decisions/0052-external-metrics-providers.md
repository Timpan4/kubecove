# ADR 0052: External metrics providers and metric history

## Status

Accepted on 2026-12-24 under the owner's delegation for roadmap Waves 2 and 3.

[ADR 0053](0053-opencost-allocation.md) builds on this record and can be changed or removed without it.

## Context

KubeCove shows live usage from `metrics.k8s.io`, which keeps no history. Many clusters already run Prometheus or a compatible store. Such a store has no knowledge of Kubernetes RBAC and often holds several clusters. A server that connects to an address its user chooses can be used to reach internal services.

## Decision

A provider is optional and belongs to one cluster context. KubeCove installs none, discovers none and contacts none until the user opens a history or cost view, or checks the provider.

### Connection

- **Kubernetes Service proxy:** requests go through the API server with the user's own cluster identity and need `get services/proxy`. The API server consumes the `Authorization` header, so such a provider cannot have a credential of its own.
- **URL:** only the desktop user or the server operator can register one. A credential needs HTTPS, except on loopback. URLs with a user, query or fragment are refused.
- Only GET is sent. Redirects are never followed.
- A loopback URL never uses the system proxy, and neither does a credential over plain HTTP. Other URLs follow the system proxy settings.

### Who owns a profile

| Host | Profiles | Credentials |
| --- | --- | --- |
| Desktop | `external-providers.json` in the settings folder, bound to the context and kubeconfig source | Native secure store, or a file named by `credentialFile` |
| Server, operator | The same file in the data directory. Sessions can read it only, and see a URL's origin without its path | `credentialFile`, for example a mounted Secret |
| Server, user | Session memory, Service proxy only. They end with the session | None |

The server stores no credential of a user. It reads operator credentials from the operator's file for each request and never writes them. A stored desktop credential is named by the provider, sign-in, origin and username. A changed endpoint therefore needs the credential again.

No result, log or error contains a credential, the provider's own text or the full URL.

### Authorization and scope

Kubernetes is asked first. KubeCove reads the target Pod, or lists the ReplicaSets and Pods of the workload, with the user's identity. A refusal ends the request before the provider sees it. Access to an operator's URL adds no further check: whoever may list the Pods sees their history.

Queries are fixed in Rust. A client chooses a template, an object and a window. Every matcher names the namespace, the exact current Pods and the profile's cluster labels, and every value is escaped. The answer is checked against the same scope, and other series are dropped. If two clusters answer for one container, the result is an error that asks for a cluster label.

### Metrics

| Template | Source | Meaning |
| --- | --- | --- |
| CPU | cAdvisor | Cores in use, as a rate |
| CPU throttling | cAdvisor | Share of throttled CPU periods. Containers without a limit have none |
| Memory | cAdvisor | Working set |
| OOM kills | kube-state-metrics | 1 while the container's last stop was an OOM kill |
| Restarts | kube-state-metrics | The running total |

Labels that Prometheus renamed to `exported_namespace`, `exported_pod` and `exported_container` are tried when the usual ones return nothing. Runtimes that report Pods but not containers read as "No data".

A missing, infinite or undefined sample is a gap, never zero. Prometheus itself repeats a sample for up to five minutes, and a rate covers at least four minutes, so a shorter gap can stay hidden.

CPU use and memory also carry the sum of the requests and of the limits of the target's Pods, counted as the scheduler counts them. The sums are today's values, not history. A sum is absent when a container has no value, because a partial sum is not a limit. Finished Pods do not count.

### Limits

30 days, a 15-second step, about 1,000 steps, 50 Pods, 50 series, five templates, 8 MiB of decompressed response and 15 seconds for each request. Requests can be cancelled. A limit that cut something off is reported.

## Consequences

- Only Pods that exist now are included. The view says so for every workload. Samples are found by Pod name, so a `StatefulSet` Pod, or a Pod whose name can be used again, also shows samples of an earlier Pod with that name. The view says so. The Pod's start time does not separate them exactly, because a rate and Prometheus's five-minute repeat reach back across it.
- A user of a server registers a provider again after a new sign-in. An operator can register it for everyone.
- A desktop profile is hidden when the kubeconfig sources change, because it is bound to them.
- A provider with several clusters and no pinned label is detected only when its samples name the cluster in a common label. Otherwise Pods of the same name, such as `web-0`, cannot be told apart.
- The keyring adapter moved from the GitOps crate to the Kubernetes crate. The Argo CD store and its server file are unchanged, and [ADR 0021](0021-file-credential-store-without-keyring.md) needs no new kind of entry.

## Owner decision

Each point is the safer choice and the recommendation. The owner can change it separately.

1. **Server users and URLs.** Recommended: operator only. An allowlist would be the next step.
2. **User profiles on a server.** Recommended: session memory. Durable profiles wait for [ADR 0023](0023-multi-user-sessions-and-persistence.md).
3. **RBAC for history.** Recommended: reading or listing the Pods. The stricter option also requires `pods.metrics.k8s.io`.

## Proof

Unit tests use a fake cluster and provider: known samples, gaps, timeout, oversized and foreign answers, redirects, denied Pods, other namespaces and clusters, renamed labels, label injection, credentials and server sessions. Shared scenarios in `e2e/parity/scenarios/external-metrics.json` cover both clients. A real Prometheus in the Kind lab is still needed.
