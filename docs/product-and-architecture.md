# Product and architecture

KubeCove is a Kubernetes workspace for cluster inspection, GitOps context, and guarded troubleshooting workflows. It runs as a local desktop app or as a headless server with independent concurrent sessions on a remote host with cluster access. The desktop clients store workspaces and settings locally. With [per-user access](kubernetes-users.md#saved-workspaces), the server stores each person's workspaces. Server-side settings remain proposed ([ADR 0023](decisions/0023-multi-user-sessions-and-persistence.md)). This document records KubeCove's current product principles, system boundary, and module shape. User procedures belong in the [KubeCove Wiki](https://github.com/Timpan4/kubecove/wiki). Decisions with durable architectural consequences belong in [ADRs](decisions/).

## Product identity

KubeCove is a local desktop Kubernetes workspace for operators and application developers. It keeps cluster context and namespace scope visible while moving from broad health signals to resource evidence.

The product is inspection-first. Its governed exceptions are:

- Pod and selector-backed Service port forwarding;
- exact-Pod exec;
- selected-resource YAML apply;
- selected-resource Actions for Deployment, StatefulSet, DaemonSet, Pod, and ConfigMap, as defined by [ADR 0024](decisions/0024-resource-actions-review.md);
- reviewed Argo CD refresh and sync operations.

These are typed workflows with visible targets. KubeCove is not a free-form mutation console or a wrapper around arbitrary shell commands.

## Product principles

### Keep scope explicit

A workspace stores local navigation scope: contexts, cluster-group members, namespaces, kinds, shortcuts, saved Service port-forward presets, layout preferences, and reviewed RBAC risk context under [ADR 0019](decisions/0019-reviewed-rbac-risk-context.md). It does not copy kubeconfig credentials or persist selected Kubernetes objects as authoritative state. RBAC reviews contain only scoped annotations and evidence fingerprints; they never replace live policy evidence. A workspace also persists one Argo inspection preference: Automatic, Kubernetes, or one Connected profile. Automatic selection uses the first healthy profile in saved order whose cluster context and workspace ID exactly match.

```text
Cluster group -> Cluster/context -> Namespace -> App/owner -> Resource
```

Restoring a workspace fetches live state for its available scope. Missing saved contexts, namespaces, or kinds remain visible so the operator can correct the scope rather than silently inspecting something else.

### Start broad, preserve the path to evidence

The main workflow has three complementary surfaces:

- tables answer what exists and which objects need attention;
- details answer what evidence is available for one exact object;
- topology answers how loaded objects are connected by ownership or network relationships.

Health labels, incident signals, topology, and metrics are navigation evidence. They are not root-cause conclusions. Empty and partial states must remain explicit.

### Keep Kubernetes useful without integrations

The resource browser works without Argo CD, Flux, or Helm. GitOps and package information enrich Kubernetes inspection rather than replacing it.

- Argo CD and Flux discovery starts from installed Kubernetes Custom Resource Definitions.
- Flux remains Kubernetes-API-first. Its only writes are the reviewed reconcile, suspend and resume of [ADR 0039](decisions/0039-guarded-flux-operations.md).
- Helm reconciliation compares decoded release manifest references with live Kubernetes evidence and remains inspection-only.
- Connected Argo CD uses an eligible HTTPS profile for bounded, whole-result inspection and reviewed operations. When a Connected inspection fails, the backend discards partial Connected data and, when possible, returns one complete Kubernetes result with visible fallback provenance.

### Guard every operation

An operation must expose one exact target and expected effect before execution. It should be narrow, permission-aware, reversible where practical, and separated from browsing.

New operation families require an ADR. Existing contracts are defined by:

- [ADR 0003](decisions/0003-guarded-live-sessions.md) for live sessions;
- [ADR 0004](decisions/0004-guarded-cluster-operations.md) for scale, restart, and delete;
- [ADR 0005](decisions/0005-guarded-pod-exec-sessions.md) for Pod exec;
- [ADR 0006](decisions/0006-guarded-selected-resource-yaml-apply.md) for YAML apply;
- [ADR 0013](decisions/0013-argocd-connected-inspection-and-operations.md) for Argo CD inspection and operations;
- [ADR 0024](decisions/0024-resource-actions-review.md) for selected-resource Actions and change review.

Selected-resource Actions use a typed allowlist. Deployment supports replica changes, pause or resume, restart, rollback to an owned ReplicaSet revision, container edits, metadata edits, and exact deletion. StatefulSet supports replica changes, restart, container and metadata edits, and exact deletion. DaemonSet supports restart, container and metadata edits, and exact deletion. Pod and ConfigMap support metadata edits and exact deletion. Container edits change a named regular container's image, literal environment variables, or resource requests and limits. Metadata edits change the selected object's labels and annotations, not its Pod template or selector. Dynamic resources and Secret edits are outside this allowlist.

Pending edits for one object are reviewed together as one atomic patch. Rust checks permissions and asks the API server for a dry-run; the review compares the current YAML with the API-server-produced result. Execution requires the reviewed object's UID and resourceVersion to remain current, then repeats the dry-run and applies with optimistic concurrency or delete preconditions. A failed dry-run never proceeds. Settings > Advanced can skip the successful change-review screen after a warning; it does not skip dry-run, and deletion always opens a clear confirmation dialog with an explicit Delete button and no typing. The selected-resource YAML editor retains its separate second **Apply** step.

## Trust boundary

The Svelte frontend is untrusted relative to the Rust backend.

- Raw kubeconfig contents, tokens, client keys, and certificate data stay backend-side.
- The frontend cannot run arbitrary shell commands.
- The GPUI desktop client calls the shared Rust backend directly. The Svelte client calls it through the server's authenticated HTTP and WebSocket adapters. Kubernetes access uses `kube-rs`.
- Connected Argo CD credentials, TLS handling, request limits, Secret redaction, preflight or operation-session state, and execution stay backend-side.
- Frontend responses are bounded, serialized summaries, details, YAML, stream events, results, or typed errors.
- Secret disclosure is explicit and transient. Connected Argo Secret payloads are redacted before crossing the boundary.

Argo operation reviews are five-minute, single-use Rust sessions. The desktop uses native credential storage. The headless Unix server uses native credential storage when available and can fall back to the protected file store defined by [ADR 0021](decisions/0021-file-credential-store-without-keyring.md). Before execution, Rust revalidates the allowlisted request, exact scope, available connection or Kubernetes client, and Application identity; resource actions are checked against the current server report. Execution remains bound to the reviewed transport.

Resource Browser and GitOps provide `Refresh (clear cache)` inside a compact live-status menu, in the resource status area and beside the GitOps heading. It clears the relevant backend cache and reloads active reads, including open details, without resetting filters or selection. The menu shows connection details and refresh failures without a dedicated refresh row. Each resource watch reports its own health. Forbidden watches stop retrying and show permission warnings; permitted watches stay live. Readable resources without watch access reload at the existing 15-second Argo inspection cadence. A partially permitted scope shows `Live (limited)`; a scope without permitted watches shows `Polling (limited)`. Other disconnected watches retry startup and reload the view at the same cadence; established watches reconnect in the backend. Normal watch renewals preserve connection status and do not trigger a full refresh. New views receive the current state of shared watches immediately, including permission warnings. Denied reads remain visible as warnings and do not fail the whole refresh. Other reload failures remain distinct from connection failures and retry until they succeed.

Argo CD Refresh and Hard refresh remain separate controller operations. Both stay disabled while an operation is pending. KubeCove reads the current Application before review and tracks accepted operations until controller evidence confirms completion or failure. An observation failure remains visible and retries without resubmitting the operation. Tracking continues across views within the same workspace and cluster context while KubeCove remains open. Application lists follow watch events, with periodic reloads only during recovery, and show observed operation phases and refresh requests, including external operations; details show resource results and failure messages supplied by Argo CD.

AI agents are a separate, opt-in client type. Each host can serve read-only MCP tools behind a dedicated bearer token that opens nothing else; tool results are compact, bounded and Secret-redacted, and no tool changes the cluster ([ADR 0028](decisions/0028-read-only-mcp-server.md)). Write tools for agents need their own ADR.

`kubectl`, Helm CLI, Argo CD CLI, and Flux CLI are not core data paths. A new CLI-backed integration or broader filesystem boundary requires its own security review and ADR.

## Frontend shape

GPUI Kit powers the desktop client on Linux x64, macOS Apple silicon and Windows x64. The desktop and Svelte browser clients share the Rust backend and acceptance scenarios under [ADR 0029](decisions/0029-gpui-native-client-and-feature-parity.md). See the [native client guide](../rust/gpui/README.md) and [release guide](release.md#native-gpui-client).

The Svelte application shell lives under `src/app/svelte/`. Feature code owns domain surfaces; shared components and pure logic remain separate.

```text
src/
  app/svelte/            app shell, surfaces, settings, shared frames
  components/            shared UI primitives and display components
  features/
    app-updates/
    argo/
    command-palette/
    gitops/
    helm/
    incidents/
    live-sessions/
    rbac/
    resource-detail/
    resources/
    session-dock/
    workspaces/
  lib/                   stores, types, pure logic, typed server command wrappers
```

Frontend rules:

- components use typed wrappers in `src/lib/tauri.ts`, not raw `invoke()` calls;
- feature-specific UI stays in `src/features/<area>/`;
- reusable primitives stay in `src/components/`;
- selected context, namespace scope, kind scope, workspace, resource, detail view, and operation targets remain explicit state;
- credentials and broad raw Kubernetes objects do not become general frontend state.

Detailed placement and hygiene rules live in the [engineering handbook](handbook/).

## Headless server mode

`kubecove-server` is a separate binary that embeds the browser build and exposes the existing command surface through authenticated HTTP and WebSocket adapters. It runs as one OS user on a remote host or in an operator-deployed container, with independent client sessions. It does not deploy an agent or resources into Kubernetes. See [ADR 0020](decisions/0020-headless-server-mode.md) for the current transport and session contract, proposed [ADR 0023](decisions/0023-multi-user-sessions-and-persistence.md) for private-source provisioning and persistent user data, and the [Kubernetes example](../deploy/README.md) for operator setup.

The server binds to loopback by default and requires authentication, including on loopback. Each server runs exactly one mode. The default is a fresh per-start token. Operators can instead select verified Cloudflare Access or OIDC browser sign-in without a separate token. Both require native TLS and an exact HTTPS public origin and bind resume credentials to the verified subject; see [ADR 0022](decisions/0022-oidc-server-sign-in.md) for OIDC. Sign-in controls who may use KubeCove. Kubernetes uses the server's configured credentials by default. With `--oidc-kubernetes-credentials <AUD>`, requests instead use each session's verified ID token, and Kubernetes RBAC evaluates that user. With `--kubernetes-impersonation`, the server impersonates each signed-in user, and with either route it keeps identity, blocks and revocation in `users.kubecove.io` objects ([ADR 0056](decisions/0056-kubernetes-native-users-and-access.md), [operator guide](kubernetes-users.md)). With impersonation, operators can also register other clusters as `clusters.kubecove.io` objects. Kubeconfig sources remain shared operator configuration; client sessions cannot change them. A non-loopback TCP listener requires explicit remote mode and TLS. Browser clients normally connect through an SSH local forward; desktop remote mode uses its Rust backend as the HTTP and WebSocket client for token and OIDC servers ([ADR 0031](decisions/0031-gpui-remote-sign-in.md)). Browser port forwards bind to server loopback, while desktop remote forwards tunnel to laptop loopback. Each session owns its streams, exec sessions and forwards. A fresh login leaves existing sessions active; explicit close or grace expiry cleans up only the matching session.

The server's data directory stores kubeconfig-source settings, source paths, and startup credentials. Saved workspaces and UI settings currently use client `localStorage`, and navigation snapshots use client `sessionStorage`. With per-user access, saved workspaces are `workspaces.kubecove.io` objects instead ([ADR 0056](decisions/0056-kubernetes-native-users-and-access.md#saved-workspaces)). On Unix, the token is mode `0600` in a private `0700` directory. When native credential storage is unavailable, the Unix server may store connected credentials and operation sessions in the encrypted file store from [ADR 0021](decisions/0021-file-credential-store-without-keyring.md). That store protects against other OS users, not processes running as the same user, root, or backups containing both files.

## Backend shape

The Rust backend is a workspace of private crates with a shared library as its entry point. Independent command domains compile separately. Both hosts use the same contracts and session infrastructure.

```text
rust/
  src/                   shared command exports, cross-domain cancellation, benchmark aggregation
  crates/
    models/              serde contracts, health assessment and typed errors
    kube/                clients, session scope, shared projections, caches and diagnostics
    inspection/          resources, topology, metrics, RBAC, incidents and guarded operations
    live/                watches, logs, exec and port forwarding
    gitops/              Argo CD, Flux and Helm
    host/                usage, native files and desktop remote client
  gpui/                  native desktop workspace
  server/                headless server workspace and transport adapters
```

See [private backend crates](../rust/crates/README.md) for dependency direction and workspace checks. Both hosts use `kubecove_lib::{commands, models, runtime}` and have independent lockfiles and build profiles.

Backend rules:

- domain crates' `commands/` modules own handlers and command-domain helpers;
- `kubecove-models` owns structured frontend contracts;
- commands return frontend-safe data and user-visible serialized errors;
- normal resource access uses typed or dynamic Kubernetes APIs, not shell commands;
- cancellation, stream/session cleanup, response bounds, and redaction are part of each applicable command contract;
- a separate shared Kubernetes service layer is justified only when commands are no longer the sole backend consumer.

Every structured command needs a Rust model, matching TypeScript type, typed wrapper, bounded error behavior, and review for secret or filesystem leakage.

## Resource and integration strategy

Common Kubernetes kinds remain typed or semi-typed when that produces clearer summaries. Custom resources use discovery and dynamic objects. Detail and YAML requests are explicit inspection paths rather than a reason to retain every raw object in frontend state.

Priority evidence surfaces include metadata, owner references, conditions, events, logs, metrics when available, deployment revisions, topology, normalized Argo CD and Flux ownership evidence, GitOps status, Helm reconciliation, and RBAC provenance. Resource Browser, Resource Detail, topology, and Incident Workbench consume the same GitOps ownership presentation rules.

Storage diagnosis is one finite read for a PersistentVolumeClaim or a Pod that uses one. The backend verifies the claim's volume name against the volume's `claimRef` UID and returns configured rules, observed status and unknown facts as separate lists. A denied read is unknown, never missing. Both clients show those lists as they arrive, and opening a named object checks its UID again.

Argo CD, Flux, and Helm keep distinct capability boundaries:

- Argo Kubernetes transport reads CRDs and can submit only the reviewed Application operations supported by that transport.
- Connected Argo transport provides bounded HTTP inspection, comparison, and reviewed operations after explicit connection and preflight.
- Flux reads installed provider CRDs. After a review it can request a reconcile, or suspend or resume one object.
- Helm reads release and live-object evidence and does not install, upgrade, rollback, or uninstall.

Connected inspection may visibly replace a failed whole-result attempt with one complete Kubernetes result; it never mixes transports. Argo operation sessions bind execution to the reviewed transport and never switch after confirmation. RBAC inventory is observed policy evidence; exact authorization uses an explicit live access review.

## Visual and interaction direction

KubeCove uses balanced IDE density: compact enough for operational tables, calm enough for incident work. Context and target identity must stay visible. Tables prioritize scanning, details use structured sections, and topology must clarify relationships rather than decorate the screen.

Future changes should preserve explicit workspace defaults. Adaptive behavior must not silently hide scope, select a profile outside workspace policy, or broaden an operation target.

## Direction and tracking

Future work is tracked through GitHub Issues and GitHub Milestones rather than checklists in documentation. Candidate areas require evidence and prioritization there; this document does not promise delivery dates.

Security-sensitive areas such as broader exec targets, Git-writing, further Flux mutations, Helm mutations, provider CLI integration, or AI-assisted operations require a fresh ADR before implementation.

Exact dependency and application versions live in `package.json`, the backend, server and GPUI Cargo manifests and lockfiles, and release metadata. [ADR 0011](decisions/0011-rolling-kubernetes-support.md) lists supported Kubernetes minors and distinguishes API server support from full cluster validation.
