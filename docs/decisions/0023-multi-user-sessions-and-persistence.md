# ADR 0023: Multiple user sessions and persistent user state

## Status

Proposed 2026-10-11, revised 2026-12-23. Still Proposed: the owner has not accepted it. The revision adds the command inventory and isolation audit, splits the work into Wave 2 and Wave 3, and turns the open policies into numbered [owner decisions](#owner-decisions). Private sources and durable user settings are not implemented. [ADR 0056](0056-kubernetes-native-users-and-access.md#saved-workspaces) settles durable workspaces: with per-user access they are Kubernetes objects.

The product owner confirmed multiple user sessions per backend, concurrent tabs and devices for the same user, and support for both shared and per-user Kubernetes credentials. Concurrent session isolation and opt-in OIDC credential forwarding are implemented. Both operator-assigned private sources and user-provided credentials remain part of the broader multi-user plan. Their provisioning, durable storage and the policies identified below remain proposed.

Extends the concurrent-session baseline in [ADR 0020](0020-headless-server-mode.md) and forwarded credentials in [ADR 0022](0022-oidc-server-sign-in.md). Before implementing the remaining proposal, accept its ownership and persistence boundary and amend the affected contracts in ADRs [0003](0003-guarded-live-sessions.md), [0009](0009-workspace-request-cancellation.md), [0013](0013-argocd-connected-inspection-and-operations.md), [0019](0019-reviewed-rbac-risk-context.md), [0021](0021-file-credential-store-without-keyring.md) and [0022](0022-oidc-server-sign-in.md) where needed.

## Outcome

One backend serves independent users without a new login displacing another client. The same user can work in concurrent tabs or devices. Saved workspaces and user settings survive server restarts and are available after that user signs in from another client. Each client retains independent navigation and live-session ownership.

The deployment can use shared server Kubernetes credentials, per-user credentials, or both according to operator policy. Application sign-in and Kubernetes authorization remain separate. A private workspace is private application data, not an independent Kubernetes permission boundary when its owner uses shared credentials.

## Current implementation

The merged session implementation provides the baseline below. It does not implement private kubeconfig provisioning or durable per-user workspace/settings storage:

- [`Sessions`](../../rust/server/src/sessions.rs) keeps a registry of independent owners. Fresh authentication opens another session; a resume reattaches only its matching identity-bound session.
- [`BackendState`](../../rust/server/src/backend.rs) groups live cache, cancellation, streams, Pod exec, port-forwards, usage and Argo connection state per session. Channels, tunnels, socket generation and reconnect expiry also belong to that session. [`SessionScope`](../../rust/crates/kube/src/commands/helpers/session_scope.rs) isolates Kubernetes client caches, bearer slots and diagnostics.
- [`workspaceStore.ts`](../../src/features/workspaces/workspaceStore.ts) writes saved workspaces to `kubecove-workspaces` in client `localStorage`. [`settings.ts`](../../src/lib/settings.ts) persists UI preferences and Argo profile metadata to `kubecove-settings`. Neither key identifies a server or authenticated user. [`path-state.ts`](../../src/lib/path-state.ts) uses a URL hash and `sessionStorage` for navigation.
- [`kubeconfig.rs`](../../rust/crates/kube/src/commands/kubeconfig.rs) keeps `kubeconfig-sources.json` as shared operator configuration. Server sessions cannot change its source registrations or labels in any authentication mode, and a request can select only the operator's configured source ([ADR 0026](0026-cluster-access-by-intent.md)). Private-source assignment and self-service provisioning remain unimplemented.
- [`credential_store.rs`](../../rust/crates/gitops/src/commands/argo/credential_store.rs) shares one secure-store adapter, but namespaces remembered credentials and persisted operation reviews by the session's verified identity in OIDC and Access modes. Argo profile metadata remains client-persisted; it is not a durable per-user server profile.
- OIDC verifies issuer and subject, and Access verifies its configured issuer and subject. Resume credentials are bound to the verified identity. With `--oidc-kubernetes-credentials <AUD>`, each session forwards its user's verified ID token instead of kubeconfig credentials, with in-memory refresh and expiry handling. Without that opt-in, Kubernetes uses shared server credentials. Startup-token mode has no distinct authenticated user identities. Native desktop remote sign-in supports token mode and, since [ADR 0031](0031-gpui-remote-sign-in.md), OIDC.

## Command inventory

[`command_ownership.rs`](../../rust/crates/models/src/command_ownership.rs) assigns every entry of `DECLARED_COMMANDS` to one owner. It records which credentials the command can reach, which state it uses without declaring it, and whether a wrong scope would cross users. Registries that a command declares come from the contract. A test fails when a declared command has no owner or a listed command no longer exists. The table grants nothing and is not sent to clients.

| Owner | Commands |
| --- | --- |
| Session | Cluster reads, guarded operations, streams, exec, forwards, diagnostics and cancellation. Every one that `kubecove-server` serves would cross users in a wrong scope. The desktop's file dialogs and open remote connection are also here, but no server runs them. |
| User | Commands that use remembered Argo CD credentials or stored operation reviews, namespaced by verified identity, and the desktop's own saved server sign-in. |
| Operator | Shared kubeconfig source settings, YAML lint, process usage, and the desktop's MCP settings. Server sessions can read the source settings but not change them. |

## Isolation audit

Audited 2026-12-23 against the shared and forwarded-credential modes, by reading the code. Isolation comes mostly from ownership, not from keys: each session has its own registries, and client caches live in its `SessionScope`. Keys such as `(source key, context)` are therefore equal for two users with identical context names, but the maps that hold them are never shared.

Two defects were found and fixed with this revision:

- The background reload of the custom-kind catalog ran outside its session scope. With forwarded credentials it was refused, so that session kept being served the old catalog. With shared credentials it built its client in the process-wide cache instead of the session's.
- Two concurrent sessions of one user could both consume the same stored Argo CD review, because each held its own lock around the shared store. One process-wide lock now covers the read and the tombstone write.

These places are safe today but not once private sources exist. Each is a prerequisite for the slice that needs it:

| Place | Why it is not enough |
| --- | --- |
| `kubeconfig.rs`, `KubeconfigSource::key` | Hashes the variable name and file paths with a 64-bit non-cryptographic hash. It has no owner or revision, so a replaced source keeps its key. |
| `live_store.rs`, `context_cache_key`, and `client_cache.rs`, `Cache` | Use that source key and the context name. A user's own replaced or revoked source could still serve cached rows. |
| `cluster_access/clients.rs`, `client`, and `kubeconfig.rs`, `read_configured_kubeconfig` | Read and Stream intents fall back to the default kubeconfig. A missing private source would silently become the operator's. |
| `forwarded_bearer.rs`, `ENABLED` | Forwarding is one switch for the process. It strips every kubeconfig credential and would send a user's ID token to a private source's endpoint. |
| `argo/connected/credentials.rs`, `credential_key` | The key for an external HTTPS profile has no source key. |
| `argo/session.rs`, `OperationSession` | A Kubernetes review is bound to its source key and connection fingerprint, held in memory only. A Connected review is stored without a source key. |
| `resources/apply.rs`, `apply_yaml` | Has no stored review. The client returns the reviewed UID and resourceVersion, and the write is not bound to the reviewed connection. |
| `rbac/reviewModel.ts` and the workspace's RBAC records | Name the cluster context but not the source. |
| `access.rs`, `AccessIdentity::subject` | Holds the Cloudflare Access subject without its issuer. A changed team could map to an older user's data. |
| `argo/transport.rs`, `canonical_url` | Accepts any HTTPS host, including the server's loopback, where browser port-forwards of all sessions listen. An imported API server address would raise the same question. |
| `kubeconfig.rs`, `kubeconfig_sources_summary` | Sends the operator's host paths to every session. A private source needs its own summary without paths. |
| Exec plugins | Run as the server's OS user and share its on-disk login caches across sources. |
| `server/src/mcp.rs`, `McpServer::new` | MCP runs in one operator scope and must never resolve a private source. |

In startup-token mode every session is the same application user. They share remembered Argo CD credentials and stored reviews by design, and share native credential storage with a desktop app of the same OS user.

A typed credential-scope value was considered for this revision and not built. No cache key or review binding holds an ad hoc identity string today: the verified subject is stored once per session and reaches the Argo CD store and the bearer digest through `SessionScope`. The value becomes useful when a source has an owner and a revision, so its shape depends on decisions 1, 2 and 9.

## Proposed boundaries

### Users, authentication and client sessions

Use a stable server-side user ID mapped from the verified authentication mode, issuer and subject. Never use email, a display name, a bearer token or a resume token as the durable user key. Do not merge users across providers without an explicit account-linking decision.

Preserve the implemented registry of client sessions. Each session already has its own opaque session/resume credential, socket generation, backend state, channels, tunnel and port-forward registries, and reconnect timer. A resume reattaches that exact session; a fresh login creates another without transferring resources. The remaining proposal associates persisted user records and private source grants with these authenticated sessions.

Resolve user and session from authenticated request context before dispatch. A request body may select an owned workspace or allowed credential source, but cannot select another user or override ownership. Validate HTTP invokes, WebSocket control and binary frames, stream subscriptions, exec input/resize/stop, forwards, cancellation and persisted-data access against that context.

Reconnect grace continues to apply independently to each session, using the existing configured policy. Ending or expiring one session cleans up only its resources. OIDC logout revokes the current sign-in, clears its bound bearer slots, and closes the session identified by a matching resume token. Other sockets using that credential close and follow the disconnect grace policy. Browser tabs sharing the same cookie share its revocation; a separate sign-in remains valid, including one for the same subject. Preserve this contract when adding persistence. Closing a workspace or switching scope cancels only that client's finite reads under ADR 0009. Confirmed mutations retain their existing non-cancellable execution semantics and visible outcomes.

Proposed token-mode compatibility: treat the shared startup token as one stable local application user, with concurrent sessions and a durable profile independent of the token value. Token holders share that user's data and cannot claim separate private profiles. OIDC or Access supplies distinct users. Keep native desktop token support; native OIDC/Access sign-in follows [ADR 0031](0031-gpui-remote-sign-in.md).

### Kubernetes credentials and operator policy

The server already supports shared credentials and opt-in per-user OIDC forwarding. The remaining proposal adds explicit source assignment and selection:

| Model | Credential owner | Workspace behavior |
| --- | --- | --- |
| Shared | Server operator | Uses an operator-enabled shared source; Kubernetes RBAC evaluates that source's credentials. |
| Forwarded OIDC ID token, implemented | Signed-in user | With `--oidc-kubernetes-credentials <AUD>`, uses the user's verified ID token and Kubernetes RBAC. No kubeconfig upload or durable credential storage is required; refresh stays in server memory. |
| Private source, proposed | One application user | Uses a source assigned to that user; other users cannot select it or receive its summaries or credentials. |

Proposed operator policy can enable shared sources, per-user sources, or both. Each workspace records its selected source scope and stable source ID. If both are available, creation and any later switch show the credential model and target context explicitly. Changing a source invalidates affected reads, connections and operation reviews using the existing scope-change rules. A missing, expired, revoked or forbidden private source never silently falls back to shared credentials, including service-account or default kubeconfig discovery.

Resolve authorized sources in Rust before constructing a Kubernetes client. Include credential scope in client/cache keys, discovery, live-store lookups, Argo profile eligibility, operation reviews and RBAC review fingerprints. Identically named contexts or workspaces from different users or credential sources must not collide. Frontend-supplied paths or environment-variable selectors cannot bypass the allowed source set.

Keep listener, TLS, authentication configuration, data directory and shared kubeconfig registration operator-owned. User settings cannot change these global values. Separate presentation preferences such as source labels from source registration. The remaining provisioning scope includes both operator assignment and self-service credentials. Operator policy determines which methods a deployment permits. These paths are not prerequisites for the already implemented concurrent-session baseline.

### Credential provisioning

Operator assignment registers a server-managed source and grants it as shared access or private access for a specific user. Assignment and revocation are operator actions; knowing a source ID or server path never grants access. Existing host kubeconfig and mounted service-account sources remain supported through this path.

Self-service lets an authenticated user import, replace and remove their own Kubernetes credential source. The proposed browser flow uploads a user-selected file directly to a dedicated authenticated Rust endpoint, without parsing its raw contents into frontend application state. The desktop flow reads a selected file in desktop Rust and sends it through the typed remote path. Neither flow returns kubeconfig contents, tokens, private keys or certificate data to the frontend. Show a sanitized context/endpoint preview before committing the private source, and make its owner and credential model visible in workspace selection.

Parse and validate in Rust before storing or constructing a client. Enforce the existing transport body limits and define any additional format bounds from the supported credential contract before implementation. Resolve kubeconfig references deliberately: uploaded server-side file paths cannot read arbitrary host files, and uploaded environment settings cannot choose another user's credentials. Support self-contained token and certificate credentials; report missing external material or unsupported authentication explicitly rather than silently falling back. Store private credential material in user/source-namespaced secure storage, extending ADR 0021 where needed, with only sanitized source metadata in preference records. Replacement and removal invalidate all affected clients, caches, connections and reviews for that source while leaving unrelated sources and sessions intact.

Proposed exec-plugin policy: reject uploaded executable commands, arguments and environment overrides by default. If a deployment needs exec-based authentication, the operator supplies a trusted helper definition with its executable, invocation and allowed inputs. An uploaded source can reference only an authorized helper definition; it cannot supply arbitrary server commands or filesystem paths. Confirm the helper contract and supported authentication forms before implementation. This validation belongs to the proposed user-provided credential path.

### Persistent workspaces and settings

The server becomes authoritative for remote user data. Use versioned, typed records keyed by server-side user ID, with a revision checked on writes. Reuse the current workspace and persisted-settings schemas where compatible; validate persisted and imported fields in Rust and do not serialize store functions or runtime state. New frontend persistence and source commands need serde models, TypeScript types and wrappers in `src/lib/tauri.ts`, with typed application errors across both transports.

| Data | Owner and persistence |
| --- | --- |
| Saved workspace scope, layout, pinned/recent entries and port-forward presets | User-owned server records. Preserve existing workspace IDs within that user. |
| UI settings, Argo profile metadata and workspace connection preferences | User-owned server records. Keep safety defaults and explicit opt-ins. |
| RBAC review notes and fingerprints | Private user/workspace/source records under an amendment to ADR 0019; excluded from sharing exports. |
| Remembered Argo credentials and operation reviews | Preserve implemented identity-namespaced secure storage under ADRs 0013 and 0021. Extend review binding to private source scope while retaining reviewed-target binding, expiry, restart revalidation and single-use behavior. |
| Per-user Kubernetes credentials | Rust-only secure storage and both provisioning paths above, separate from general preference JSON and workspace exports. |
| Active navigation, selection, query results and revealed Secrets | Client-session state. No durable cluster snapshots or Secret values. |
| Running streams, logs, exec, tunnels and port forwards | Session memory only. Resume within grace; do not restore running handles after a server restart. Saved presets remain separate. |
| Listener, authentication and shared source configuration | Operator-owned server configuration. |

A write acknowledges success only after durable commit. Reject a stale revision with a typed conflict containing the current safe record/revision; keep the client's unsaved edit available for explicit reload or reapply. Do not silently overwrite another tab's changes. Treat deletions as revisioned writes too. Notify other sessions of changed revisions so their saved-state views can refresh without moving their active navigation or live sessions. Network and storage errors remain visible; do not replace failed reads with an empty profile or silently save only to client storage.

Proposed initial storage is versioned per-user JSON under the private data directory, using a per-user write lock, revision comparison and atomic durable replacement. Use server-generated storage IDs rather than subjects or client IDs as filesystem paths. Keep one server process writing that directory, including the current single-replica deployment. A database and multi-replica storage remain unselected; introduce them only if measured requirements exceed this storage contract. Preserve a readable existing record on failed validation, interrupted writes or unsupported schema upgrades. Define platform-specific durability and permissions before accepting this storage mechanism.

Remote browser and desktop stores load only after authentication and server/user identification. Key any client cache by both server and user, and clear prior-user memory on logout or account/server changes before mounting another workspace. Keep local desktop persistence local. A remote connection failure cannot hydrate a different server's or local desktop's workspace as a fallback.

### Migration

Existing browser storage has no trustworthy user owner. Offer explicit, previewed import into the signed-in user's server profile; never assign it to the first person who logs in or upload it automatically. Reuse workspace import validation and conflict choices. Retain the original client data until the server confirms the write and the user chooses to remove it.

Existing server kubeconfig sources remain shared operator configuration unless explicitly assigned otherwise. Current OIDC/Access Argo credentials and operation reviews already use verified-identity namespaces. Legacy unnamespaced entries are not read through those namespaces and require credentials to be entered again. Any later migration of legacy entries or remapping to durable user IDs must require explicit ownership and invalidate unowned reviews. Do not expose them to every signed-in user. Preserve originals during migration and version the new storage so an older server cannot silently overwrite it.

## Delivery sequence and proof

This is a design proposal, not a status checklist. GitHub Issues hold ownership, release targets and progress. Accept the decisions each slice needs, and amend the affected ADRs, before implementing it.

### Wave 2: private source resolution

1. Add a granted source policy at the ADR 0026 seam, with operator-assigned grants. Close the prerequisites in the [isolation audit](#isolation-audit). Prove that two users with identically named contexts cannot read, connect or execute with each other's sources or review IDs, over HTTP, WebSocket and native remote sign-in. Prove that a missing, expired or revoked source never uses shared credentials.
2. Add self-service import, replace and remove behind operator policy. Cover malformed and oversized uploads, external file references, exec plugins, refused addresses, secure-store failures, and replacement and removal during live work.

Another login, reconnect, scope switch, logout or grace expiry must leave unrelated sessions active throughout. Wave 2 stores grants and private credentials only. Saved workspaces and settings stay in the client.

### Wave 3: durable workspaces and settings

1. Add versioned per-user workspace and settings records with revision-checked writes and deletes, typed conflicts, and remote adapters in both clients. Prove restart recovery, loading on another device, stale-write and deletion conflicts, visible failed saves, and separation by user and server.
2. Add the explicit, previewed migration from client storage.
3. Settle saved-forward auto-start (decision 10) before a stored workspace can start a forward.

Before Wave 3 the owner must also decide which preferences follow devices, who owns migrated data, and whether the proposed file store and its durability rules are accepted. Workspace sharing between users is a separate decision and not part of either wave.

### Proof for both waves

Run browser E2E with independent identities and clients, plus native desktop regressions. Keep redacted reports under `e2e/artifacts/`. Cover source revocation, interrupted writes and a server restart with active sessions. Unit tests or source inspection alone cannot establish isolation. Keep Host and Origin checks, TLS, authentication expiry, Secret redaction and guarded operations unchanged unless separately amended.

## Owner decisions

None of these is accepted. Each can be answered with its number and a letter. Decisions 1, 2, 7, 8, 9 and 11 block operator-assigned sources. Decisions 3 to 6 block only self-service import. Decision 10 blocks only Wave 3.

### 1. Stable user ID

- **A. Derive it:** a hash of authentication mode, issuer and subject. It needs no user table. A changed issuer creates a new user, and moving data between users is an explicit operator action.
- **B. Generate it:** a random ID in a server table. It allows account linking later, but losing the table orphans every user's data.
- **C. Keep the subject string** as today. An Access subject then stays ambiguous when the team changes.

Recommendation: A. The startup token maps to one fixed local user. Email and display name are never keys. Existing remembered Argo CD credentials are entered again once.

### 2. Who grants private sources, and in what order

- **A. Operator first:** the operator assigns host kubeconfig sources to named users in an operator-owned file. Self-service follows behind a policy that is off by default.
- **B. Both together:** one larger release that also needs decisions 3 to 6 first.
- **C. Operator only:** no user credentials are uploaded, and users depend on the operator for every change.

Recommendation: A.

### 3. Credential forms an import may contain

- **A. Self-contained only:** inline CA, inline client certificate and key, or a static bearer token. File paths, passwords, auth providers, impersonation, proxies and disabled TLS verification are refused with a reason.
- **B. Bearer token only:** smallest surface, but excludes common certificate kubeconfigs.
- **C. Anything `kube-rs` accepts:** an upload could then read server files or run commands.

Recommendation: A.

### 4. API server addresses an import may name

The server connects to this address, so an import can reach whatever the server's network can.

- **A. Operator allowlist:** import stays off until the operator lists addresses.
- **B. Any HTTPS address except loopback and link-local:** easier, but still exposes internal services.
- **C. Any address:** no protection.

Recommendation: A.

### 5. Exec plugins and helpers

- **A. Refuse exec in every import** and build no helper contract now. Operator-assigned sources keep using exec plugins, which run as the server's OS user.
- **B. Named operator helpers:** an import may reference a helper the operator defined, with fixed inputs. It needs its own contract and tests.
- **C. Allow uploaded commands:** any user could run code on the server.

Recommendation: A, with B only when a deployment needs it. Operators must separate plugin login caches between users.

### 6. Storage for imported credentials

- **A. Extend ADR 0021:** store each source in the active secure store under its user and source ID. Without a keyring this is the encrypted file, which does not protect against root, the server's own user, or a backup holding both files. An unavailable or too small store fails the import.
- **B. Memory only:** nothing at rest, but users import again after every restart.
- **C. External secret manager:** strongest, with a new dependency and operator setup.

Recommendation: A. ADR 0021 currently allows exactly two kinds of entry and must be amended to add this one.

### 7. Fallback to shared credentials

- **A. Never, for any intent:** a missing, expired, revoked or refused private source is an error, also for reads and streams.
- **B. Refuse only for writes:** reads could then silently show another credential's view.

Recommendation: A. Shared sources keep today's behavior.

### 8. Effect of replacing or revoking a source

- **A. Immediately:** end its clients, caches, streams, terminals, forwards, Argo CD connections and pending reviews in all of that user's sessions. Other sources and users are unaffected. A write already sent cannot be recalled.
- **B. Next request:** open terminals and forwards continue with revoked credentials.
- **C. When the session ends:** simplest, and the least safe.

Recommendation: A.

### 9. OIDC credential forwarding together with private sources

- **A. One or the other per server:** startup refuses both.
- **B. Per source:** a user's ID token goes only to operator-registered clusters, and private sources use their own credentials. Forwarding must first stop being process-wide.

Recommendation: A for Wave 2. B can follow without changing stored grants.

### 10. Saved-forward auto-start

- **A. Off for server profiles:** each client offers "Start saved" and never starts a stored forward by itself. Local desktop behavior stays.
- **B. One client at a time:** a lease picks the client, which adds expiry and takeover rules.
- **C. Every client starts its own:** forwards duplicate, and fixed ports conflict on the server.

Recommendation: A.

### 11. Amendment to ADR 0026

- **A. Amend it:** add a granted policy beside local and operator. A selector resolves only to a source granted to the session's user and is refused before any file is read. The source key includes its owner and revision. Granted sources fail closed for every intent. MCP cannot use them. The client intents and wire arguments stay as they are.
- **B. Write a separate ADR:** ADR 0026 stays unchanged, and the selector rules live in two records.

Recommendation: A, in the same change as the first Wave 2 slice.

No release date, database, session quota or new timeout is selected by this plan.
