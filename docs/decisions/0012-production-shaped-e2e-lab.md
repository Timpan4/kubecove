# ADR 0012: Production-Shaped E2E Lab

## Status

Accepted.

## Context

The deterministic Kind lab originally used one-node workloads, hand-written permissive Argo CD CRDs, and Argo objects with no controllers or reconciliation. That covered API parsing but could not prove GitOps status, controller ownership, networking policy, metrics, storage, ingress, or incident inspection against real implementations.

The lab must stay isolated, reproducible, and small enough for local development and CI. It is not a production availability or scale simulator.

## Decision

`e2e:real` and `dev:kind` use the same production-shaped, one-node lab.

- Kind disables its default CNI. Cilium is the CNI and policy engine; kube-proxy remains enabled for Docker and Podman portability.
- The runner bootstraps pinned Cilium and Argo CD manifests only until the cluster can reconcile itself. It creates no Helm releases for them.
- A cluster-internal, read-only Git daemon serves run-specific desired state. One root Argo CD Application creates restricted projects, self-manages Argo CD, adopts Cilium, installs metrics, dynamic local storage, and Traefik, and generates healthy tenant applications.
- A separate Helm release represents direct Helm ownership and contains one declared, deterministic CrashLoop incident. It is not presented as Argo-managed.
- Represented platform capabilities use real controllers and status. Source-controlled fake CRDs and fabricated controller status are not allowed.
- Charts, manifests, tools, node images, and workload images are version- or digest-pinned. Downloads used by the runner are checksum-verified.
- Readiness is condition-based. Platform applications must be Synced and Healthy; the exact declared incident is the only expected unhealthy workload.
- Diagnostics contain allowlisted metadata/status plus bounded logs from the credential-free lab controllers and declared incident. Redaction still runs over every text artifact. Diagnostics exclude Secrets, kubeconfig contents, credentials, environment dumps, repository contents, and unfiltered Kind logs.

The lab pins Cilium 1.20.3. Its upstream tested matrix is Kubernetes 1.33–1.36. KubeCove also exercises 1.37 in its CI E2E matrix; that combination is validated by KubeCove's own matrix, not an upstream Cilium support claim.

## Consequences

The lab costs more startup time and memory than static fixtures, but it proves the Kubernetes states KubeCove displays. One fixture graph also prevents `dev:kind` and real E2E behavior from drifting.

The lab does not model multi-node scheduling, high availability, cloud load balancers, service mesh, certificate management, or production capacity. Add a controller only when it proves a KubeCove surface.

Argo CD and Cilium upgrades are deliberate maintenance changes. Each upgrade must refresh checksums and pass the full Kubernetes matrix from ADR 0011 before the documented pins change.

## Amendment 2026-12-24: a second lab with several Nodes

Status: Accepted on 2026-12-24 under the owner's delegation for roadmap Waves 2 and 3.

One Node cannot prove that a drained Pod runs again somewhere else. `KUBECOVE_E2E_LAB=nodes` selects a second lab for the Plan, Node drain, debug container and file transfer specs. Without the variable the runner keeps the one-node lab above.

- The nodes lab has one control plane and two workers, with the same pinned Kind, Node image, kubectl and Cilium. It installs no Argo CD, Traefik, metrics, storage or Helm fixtures, because no spec there reads them.
- CoreDNS and the Cilium operator run on the control plane. A worker then holds only DaemonSet Pods and what the spec created, so the API server's own eviction count proves how often KubeCove evicted.
- The same runner creates the cluster, writes the same ownership record and deletes only that cluster on success, failure or interrupt. The existing cleanup command works for both labs.
- Specs cordon Nodes only in the runner's own cluster, and uncordon them after each case. Every object they create carries the run's marker.
- CI does not run this lab. It runs on request with `bun run e2e:nodes`.

Owner decision: accept the second lab, or add workers to the production-shaped lab. The recommendation is the second lab. Workers in the first lab would add their memory to every run, and a drain would move Argo CD and Traefik in the middle of other specs.
