# Engineering and Governance

User-facing procedures start in the [public Wiki](https://github.com/Timpan4/kubecove/wiki). This directory contains engineering references, governance, and the source used to publish Wiki pages.

## Public product documentation

- [Getting started and downloading](https://github.com/Timpan4/kubecove/wiki/Install-and-Update)
- [Run KubeCove on a remote host](https://github.com/Timpan4/kubecove/wiki/Remote-Server)
- [Kubernetes resource browser and topology](https://github.com/Timpan4/kubecove/wiki/Resource-Browser)
- [Argo CD and Flux integration](https://github.com/Timpan4/kubecove/wiki/GitOps-Argo-CD-and-Flux)
- [Helm inspection and reconciliation](https://github.com/Timpan4/kubecove/wiki/Helm-Reconciliation)
- [Security, data handling, and architecture](https://github.com/Timpan4/kubecove/wiki/Safety-Data-and-Architecture)

## Engineering

- [Kubernetes-native users and access](decisions/0056-kubernetes-native-users-and-access.md): generic OIDC, in-cluster `User` CRDs, `kubectl`-matching Kubernetes RBAC via token forwarding or impersonation, Helm hardening profiles, and multi-cluster / future Agent mode direction.
- [Node drain](decisions/0046-node-drain.md): what a drain previews, how each Pod is evicted, and what a stop, a failure or a reconnect leaves behind.
- [Reviewed ephemeral debug containers](decisions/0048-ephemeral-debug-containers.md): the images, commands and security profiles KubeCove can add to a live Pod, what the review shows, and how a terminal attaches.
- [Multi-object Plans](decisions/0045-multi-object-plans.md): how several objects are reviewed as one Plan, how each item runs, and what a stop, a lost answer or a reconnect leaves behind.
- [Fleet comparison](decisions/0055-fleet-comparison.md): one read per context, certificate dates, API versions that an upgrade removes, and what is stored.
- [GitOps definition changes](decisions/0051-gitops-definition-changes.md): drafts, the affected set, how each difference is known, and reviewed direct changes and retirement.
- [Container file transfer](decisions/0049-container-file-transfer.md): reviewed downloads and uploads over Pod exec, their limits, and what a checksum does and does not prove.
- [Helm release management](decisions/0050-helm-release-management.md): the render-only engine, what a review binds, chart sources, and what a run does and does not prove.
- [Argo CD advanced sync](decisions/0043-argocd-advanced-sync.md) (proposed): selective sync, revisions per source, destructive options, and why automated sync blocks rollback.
- [Offline manifest projects and Kustomize rendering](decisions/0047-offline-manifest-projects.md): which files are read, the bounded renderer, the limits and why an offline preview never implies admission.
- [GitOps administration](decisions/0054-gitops-administration.md): the read-only Argo CD and Flux inventory, which Secret fields Rust may read, shared failure groups and reviewed Argo CD changes.
- [Flux retry reset, forced releases and image automation](decisions/0044-flux-exceptional-recovery.md) (Proposed): two separately reviewed HelmRelease requests, and why image automation has no actions.
- [Guarded Flux reconcile, suspend and resume](decisions/0039-guarded-flux-operations.md): the fields KubeCove writes, the kinds and versions allowed, the review and what its result does and does not prove.
- [Credential plugin failure detail](decisions/0038-credential-plugin-failure-detail.md): what a failed kubeconfig sign-in plugin shows the desktop user, how its stderr line is redacted, and what never leaves Rust.
- [Revoke session credentials and reauthorize reviewed actions](decisions/0037-session-revocation-and-action-authorization.md) defines session teardown, review expiry and final permission checks.
- [Install GPUI from Tauri](decisions/0036-tauri-gpui-upgrade-bridge.md) records the 0.15.x side-by-side installation and workspace migration to the consolidated GPUI client.
- [GPUI E2E flavor and agent automation](decisions/0035-gpui-e2e-flavor-and-agent-automation.md): the native client's test build, its pinned kubeconfig, and the MCP endpoint agents use to read and operate its window.
- [GPUI release bundles and updates](decisions/0034-gpui-release-bundles-and-updates.md): the native client's AppImage, app bundle and installer, its signed update manifest, and how it verifies and installs an update.
- [Multi-context resource views](decisions/0033-multi-context-resource-views.md): Resources view reads across workspace contexts, with per-context identity, targets and the ownership map scope.
- [Desktop close guard](decisions/0032-desktop-close-draft-guard.md) records how the previous Tauri client guarded window close while a YAML draft had unsaved changes.
- [Desktop remote sign-in](decisions/0031-gpui-remote-sign-in.md): OIDC sign-in, credential storage and session notices for desktop remote clients, and the rejected Access design.
- [GPUI local persistence](decisions/0030-gpui-local-preferences.md): native preference schema, local workspace and review storage, migration and runtime ownership.
- [GPUI native client](../rust/gpui/README.md) covers the desktop client and acceptance scenarios shared with the Svelte web UI under [ADR 0029](decisions/0029-gpui-native-client-and-feature-parity.md).
- [Development Workflow](development-workflow.md) — setup, local development, and checks.
- [Legacy code and test audit](legacy-test-audit.md) — removal evidence, preserved coverage, and verification boundaries.
- [Rust build measurements](rust-build-measurements.md) — private-crate boundaries, incremental rebuild evidence, and GPUI client edit-loop timings.
- [CodSpeed benchmark catalog](codspeed-benchmark-catalog.md) — current coverage, benchmark candidates, fixtures, and measurement boundaries.
- [Resource profile catalog evaluation](resource-profile-catalog.md): what the bundled KEDA and cert-manager profiles show about a catalog, and which kinds come next.
- [Built-in resource summary projection](resource-summary-projection.md) — shared list, details, and topology summary rules, kept differences, and measurements.
- [Deferred Svelte surfaces](lazy-surface-loading.md) — import boundaries and before/after bundle and native launcher evidence.
- [Engineering Handbook](handbook/README.md) — code organization, design system, hygiene, and pull request checklist.
- [Frontend memory characterization](frontend-memory-retention.md) — normal and large payload, retention, native process, and refetch measurements.
- [Backend cache diagnostics](backend-cache-diagnostics.md) — redacted cache states, counters, and retained payload measurements.
- [Server observability design](server-observability-design.md): log events, metrics, redaction and the delivery plan for the headless server.
- [Headless memory optimization](headless-memory-optimization.md) — CRD allocation cause, Linux replay, output parity, and decoder benchmarks.
- [Release footprint variants](release-footprint-variants.md) — isolated stable Cargo comparisons and package, startup, font, benchmark, and crash evidence.
- [Product and architecture](product-and-architecture.md) — current product principles, desktop architecture, and trust boundaries.
- [Release Guide](release.md) — release preparation and publishing.
- [Headless server operations](wiki/Remote-Server.md) — supported remote-host setup and secure access.
- [Per-user Kubernetes access](kubernetes-users.md): sign-in with your identity provider, `User` objects, the Helm chart, hardening options and migration from the example manifest.
- [Container and Kubernetes deployment](../deploy/README.md) — image build, RBAC choice, private k0s access, Cloudflare Tunnel and Access, and OIDC with Authentik.

## Governance

- [Domain language](../GLOSSARY.md): resource observation, shown evidence, and freshness.
- [Architecture decisions](decisions/) — accepted technical and safety decisions.
- [Planning and milestones](milestones.md) — GitHub Issue and Milestone tracking direction.
- [Multiple user sessions and persistence](decisions/0023-multi-user-sessions-and-persistence.md) — implemented session baseline and proposed persistent user workspaces, settings and migration (private-source provisioning replaced by [ADR 0056](decisions/0056-kubernetes-native-users-and-access.md)).
- [Single command contract](decisions/0025-single-command-contract.md) records the shared command declaration used by `kubecove-server` HTTP dispatch and GPUI remote access, as well as the removal of legacy name-only operation commands.
- [Cluster access by intent](decisions/0026-cluster-access-by-intent.md) — single module for Kubernetes clients named by intent, and the server's restriction to operator-configured kubeconfig sources.
- [Server observability](decisions/0027-server-observability.md): structured server logs, redaction rules and the opt-in Prometheus metrics listener.
- [Read-only MCP server](decisions/0028-read-only-mcp-server.md): opt-in read-only tools for AI agents on the desktop loopback listener and `kubecove-server --mcp`, with a dedicated bearer token.
- [External metrics providers](decisions/0052-external-metrics-providers.md): optional Prometheus-compatible history through the Service proxy or an operator's URL.
- [OpenCost allocation](decisions/0053-opencost-allocation.md): optional cost by namespace and workload, with missing intervals and prices shown as missing.
- [Security Policy](../SECURITY.md) — vulnerability reporting and support.
- [OSS Scanner](../.oss-scanner/README.md) — offline audit environment, threat model, and maintainer enrollment.
- [Contributing](../CONTRIBUTING.md) — contribution and documentation reporting process.
- [License](../LICENSE) — AGPL-3.0-or-later terms.

## Wiki publishing

`docs/wiki/` is the canonical user-documentation source. A push to `main` that changes it runs `.github/workflows/publish-wiki.yml`, which replaces the Wiki repository contents with an exact mirror.

GitHub creates the separate Wiki Git repository only after its first page exists. Before the first authorized publish, a maintainer must create the initial Wiki **Home** page if the Wiki is still uninitialized. The first workflow run must also confirm that the repository `GITHUB_TOKEN` can push to the Wiki repository; this cannot be proven without publishing.
