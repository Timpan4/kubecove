# ADR 0056: Kubernetes-native users and access

## Status

Accepted 2026-12-24. The product owner approved this decision after architectural review. Build steps 1 to 5 and the first part of step 6, registered clusters, are implemented. CI runs the [per-user access test](../../e2e/per-user-access/README.md) against every API server minor in [ADR 0011](0011-rolling-kubernetes-support.md). Agent mode is not started. Terminals, log streams and port forwards were not tested on a cluster with nodes.

An implementation detail the design did not foresee: Kubernetes charges 350,000 units of CEL cost for each authorizer check and allows 1,000,000 per rule. The escalation policy therefore splits its group checks over eight rules, and the `User` schema allows at most 16 groups.

This replaces the server-side personal kubeconfig upload and private-source provisioning proposals in [ADR 0023](0023-multi-user-sessions-and-persistence.md) (ADR 0023 stays Proposed for its remaining persistence and migration scope). It amends:

- [ADR 0020](0020-headless-server-mode.md): permits server impersonation under this boundary and defines an immediate revocation teardown path that skips reconnect grace.
- [ADR 0022](0022-oidc-server-sign-in.md): adds generic OIDC scopes, groups claim parsing, and in-memory refresh for impersonation mode.
- [ADR 0023](0023-multi-user-sessions-and-persistence.md): settles where a signed-in person's workspaces are stored, in place of its proposed file store. UI settings stay in the client.
- [ADR 0024](0024-resource-actions-review.md): binds impersonated review fingerprints to `EffectiveIdentity` (keeping exact-token binding for direct OIDC forwarding) and requires confirmation for Users UI mutations.
- [ADR 0026](0026-cluster-access-by-intent.md): disables the default-kubeconfig fallback for reads and streams in per-user mode and isolates the internal control client from command dispatch.
- [ADR 0028](0028-read-only-mcp-server.md): refuses `--mcp` alongside per-user impersonation just as it does with forwarded OIDC credentials.
- [ADR 0031](0031-gpui-remote-sign-in.md): surfaces blocked, waiting, and admin-creation-required states in GPUI remote sign-in.
- [ADR 0037](0037-session-revocation-and-action-authorization.md): extends the per-session credential slot and immediate teardown contract to impersonation identities.

## Context

KubeCove's headless server supports browser and remote GPUI desktop sessions authenticated by a startup token, Cloudflare Access, or OIDC ([ADR 0022](0022-oidc-server-sign-in.md)). Today, unless the operator enables `--oidc-kubernetes-credentials` against an API server configured for OIDC, every signed-in user shares the server's single Kubernetes ServiceAccount.

KubeCove needs a Kubernetes-native, multi-user identity and access model that works identically across homelabs, small teams, and large companies, without inventing a second permission system or requiring per-provider OIDC code.

## Decision

1. **KubeCove is a `kubectl` replacement.** Kubernetes RBAC is the sole source of truth for cluster permissions. KubeCove never defines a second cluster policy language. Every request executes under the signed-in user's verified identity and groups, so existing group `RoleBinding`s, personal user `RoleBinding`s, and admin `kubectl` permissions apply directly.
2. **One mechanism for everyone.** Homelabs, small teams, and large organizations use the exact same design, with no tiers or special-case paths.
3. **Generic OIDC.** KubeCove uses one standard OpenID Connect configuration (Authentik, Keycloak, Entra, Okta, or any compliant provider) with no provider-specific code. Identity is keyed strictly on `(issuer, subject)`, never on email or display name.
4. **Two per-user cluster routes across supported Kubernetes versions ([ADR 0011](0011-rolling-kubernetes-support.md)):**
   - **Direct OIDC ID token forwarding** (`--oidc-kubernetes-credentials`, already implemented) when the Kubernetes API server trusts the OIDC provider.
   - **Impersonation** when the API server is not configured for OIDC. By default, KubeCove matches the user's Kubernetes RBAC as-is across supported Kubernetes versions (detecting constrained impersonation support by capability rather than version string). A new KubeCove Helm chart will also provide documented hardening options: a `readOnly` deployment mode (enforced by Kubernetes constrained impersonation where available) and optional explicit group/user allowlists.
   - **Shared account / startup token** remains available for simple single-account or non-Kubernetes deployments.
5. **In-cluster `User` CRDs (`kubecove.io`).** KubeCove stores per-user state (identity, optional per-user Kubernetes username or KubeCove groups for impersonation mode, block state, admin revocation timestamp, and later owned `Workspace` CRDs) as custom resources in KubeCove's namespace. Both automatic creation on first OIDC sign-in and GitOps/`kubectl` management are supported, with a toggle to disable auto-creation.
6. **Fail closed by default, with explicit `defaultGroup` (impersonation mode).** A signed-in user with no matching OIDC groups or `User` CRD access receives no cluster access and sees a clear helper screen explaining what is missing. Operators who intentionally gate access at the OIDC application layer can configure an explicit Helm `users.defaultGroup`.
7. **Drop server-side kubeconfig uploads; Kubernetes-native multi-cluster.** Personal kubeconfig uploads are dropped from the server (the native desktop app retains local kubeconfig support). Multi-cluster starts with operator-registered `Cluster` resources in the hub (`ops`) cluster (Argo CD model), structured behind a cluster transport boundary so an optional in-cluster **Agent mode** can plug in later for firewalled clusters and delta-compressed transport to web and remote desktop clients.

## Identity and generic OIDC

One provider-agnostic OIDC configuration extends [ADR 0022](0022-oidc-server-sign-in.md):

| Setting | Meaning |
| --- | --- |
| Issuer, client ID, client secret file | Unchanged from ADR 0022. |
| Scopes | Extra scopes to request beyond `openid` (for example `profile groups offline_access`), since many providers omit groups or refresh tokens unless requested. |
| Groups claim | Top-level ID token claim name for groups, default `groups` (string or list of strings). |
| Groups prefix | Optional prefix prepended to each OIDC group to match existing Kubernetes `RoleBinding`s (for example `oidc:`). Default empty. |
| Username claim (optional, impersonation only) | Optional claim mapping a provider-assigned username without setting `User.spec.kubernetesUsername`. Must be unique, immutable, and controlled by the provider admin (never user-editable claims such as `preferred_username` or email). Warn loudly in Helm docs. |

Rules:

- Read groups only from the validated ID token.
- Treat a missing groups claim on initial sign-in as an empty group list; reject malformed claim types. If the token indicates group overage (such as `_claim_names`), surface that reason in the UI instead of a generic no-access message.
- Compare group and user names exactly without trimming, case folding, or normalization.
- Reject empty strings, ASCII control characters, leading or trailing whitespace, and non-ASCII values that HTTP header serialization (`HeaderValue::from_str`) cannot transmit intact. (Go HTTP/1.1 servers strip leading whitespace, so a leading space could otherwise bypass a prefix check.)
- For groups, drop invalid values and surface them as ignored in My Account. For an invalid username (from `usernameClaim` or `User.spec.kubernetesUsername`) or audit subject, reject the identity outright rather than silently falling back to a placeholder.
- Apply reserved-name checks (`system:*` and `kubecove:*`) to **final** values after applying `groupsPrefix`:
  - Reject any final username starting with `system:` or `kubecove:` (except the server's own placeholder `kubecove:user`).
  - Strip any provider group starting with `kubecove:` before prefixing, and reject any final prefixed OIDC group starting with `system:` or `kubecove:`. A `groupsPrefix` of `kubecove:` or `system:` is rejected at startup.
- Keep access, ID, and refresh tokens in server memory only, never persisted to disk or CRDs.
- Startup-token mode has no distinct user identity and stays on shared credentials.
- Cloudflare Access currently keys sessions on `sub` alone (`rust/server/src/access.rs`). Adopting `(issuer, subject)` for Cloudflare Access `User` CRDs changes the stored Argo CD credential namespace and requires an explicit migration plan before enabling `User` CRDs with Access mode.

## The `User` custom resource

Custom resources use the `kubecove.io` API group.

```yaml
apiVersion: kubecove.io/v1alpha1
kind: User
metadata:
  name: u-3f9c1d2a4b5c6d7e8f9a0b1c2d3e4f5a # deterministic 128-bit+ hash of length-prefixed (issuer, subject)
  namespace: kubecove
spec:                                      # admin-managed (kubectl, GitOps, or admin UI)
  issuer: https://id.example.com/          # required, immutable (self == oldSelf)
  subject: 6f1c0b7e                        # required, immutable (self == oldSelf)
  kubernetesUsername: anna                 # optional (impersonation only): reuse personal kubectl RoleBindings
  groups:                                  # optional (impersonation only): extra KubeCove-managed K8s groups
    - kubecove:viewers
  blocked: true                            # optional (omit schema default so admission allowlist stays clean)
  signInsNotBefore: "2026-12-24T10:00:00Z" # optional: revoke sign-ins issued before this time
status:                                    # server-managed display metadata only
  displayName: Anna
  lastSignInTime: "2026-12-24T09:12:00Z"
```

### Deterministic naming and creation modes (auto-create + GitOps)

- **Deterministic object name:** KubeCove accepts only `User` objects whose `metadata.name` matches a published deterministic hash (`u-<hex>`, at least 128 bits, computed over length-prefixed `issuer` and `subject`). This ensures GitOps pre-creation and auto-creation converge on the exact same object name instead of creating conflicting duplicates. On `AlreadyExists`, KubeCove re-reads the object and verifies that both `spec.issuer` and `spec.subject` match exactly. Any conflicting object fails closed and alerts admins.
- **Default (`autoCreateUsers: true`):** On a user's first OIDC sign-in, if no `User` CRD exists for `(issuer, subject)`, KubeCove creates it with only `spec.issuer` and `spec.subject`. Admins can pre-create or manage `User` CRDs through GitOps or `kubectl` at any time.
- **Admission guard for auto-create (`ValidatingAdmissionPolicy`, GA since Kubernetes 1.30):** KubeCove's own ServiceAccount holds `get`, `list`, `watch`, and `create` on `users.kubecove.io` plus `patch` on `users/status`, never `update` or `patch` on `spec`. The policy uses an explicit **allowlist** for `CREATE` requests from KubeCove's ServiceAccount: `spec` may contain only `issuer` and `subject` (so no schema default is placed on `blocked`, because Kubernetes applies CRD defaults before admission).
- **Disabled auto-creation (`autoCreateUsers: false`):** KubeCove does not create `User` CRDs (its Role omits `create`, and the auto-create admission policy is not required). An OIDC user without a pre-existing `User` CRD is denied cluster access and shown a clear screen: *"Your KubeCove user hasn't been created yet. Ask an admin to create your user"* along with their deterministic `metadata.name`, `issuer`, and `subject`.

### Schema validation and privilege-escalation guard

- `spec.issuer` and `spec.subject` are required and immutable via CEL (`self == oldSelf`).
- CRD schema validation rejects `kubernetesUsername` starting with `system:` or `kubecove:` and requires entries in `spec.groups` to start with `kubecove:` so they stay distinct from OIDC groups.
- **Escalation protection on `User` edits:** Because Kubernetes RBAC's built-in escalation checks do not cover custom resources, anyone with permission to create or patch `User` objects could otherwise grant themselves a privileged `kubernetesUsername` or `groups` entry. Ship a `ValidatingAdmissionPolicy` for human/GitOps `CREATE` and `UPDATE` on `users.kubecove.io` requiring the editor to hold `impersonate` on every username and group they set (guarded with `has()`, for example `authorizer.group('').resource('groups').name(g).check('impersonate').allowed()` and the matching `users` check).
- Document `users.kubecove.io` write access as privileged and never aggregate it into built-in `admin` or `edit` ClusterRoles.
- Storing users in a CRD avoids exposing user records to the built-in `view` role (which can read ConfigMaps).

### Admin management

There is no separate KubeCove admin role. Whoever Kubernetes RBAC permits to read and patch `users.kubecove.io` in KubeCove's namespace (and passes the escalation admission policy) can manage users through `kubectl`, GitOps, or KubeCove's Users UI. All UI user-management mutations are sent as the signed-in admin's Kubernetes identity, never as KubeCove's ServiceAccount, and require explicit confirmation dialogs. KubeCove blocks an admin from blocking themselves in the UI (`kubectl edit` remains the break-glass recovery path).

## Cluster access routes and Helm deployment profiles

### Route-specific identity rules

Direct OIDC token forwarding and impersonation derive Kubernetes identity differently and must not be conflated:

- **Direct OIDC ID token forwarding (Route 1):** The Kubernetes API server derives username and groups solely from the forwarded ID token. `User.spec.kubernetesUsername`, `User.spec.groups`, `users.defaultGroup`, `groupsPrefix`, `usernameClaim`, impersonation allowlists, and `capabilities.readOnly` have **no Kubernetes effect** on this route.
  - On Route 1, `User` CRDs are used only for blocking, admin sign-out (`signInsNotBefore`), display metadata, and (later) owned `Workspace` CRDs.
  - KubeCove displays the API server's actual view of the caller from `SelfSubjectReview` in My Account and does **not** block requests based on missing OIDC groups (preserving personal bindings that work today).
  - Server startup and Helm templates reject invalid combinations of direct OIDC forwarding with `capabilities.readOnly`, `impersonation.allowedGroups`/`allowedUsers`, or `users.defaultGroup`.
- **Impersonation (Route 2):** KubeCove computes an immutable `EffectiveIdentity` from:
  - **Username:** `User.spec.kubernetesUsername` if set, else validated `usernameClaim` if configured, else the fixed non-privileged placeholder `kubecove:user`. Never bind RBAC roles directly to `kubecove:user`.
  - **Groups:** deduplicated, sorted union of validated OIDC groups (after prefixing and reserved-name checks), `User.spec.groups`, and optional Helm `users.defaultGroup` (only when explicitly configured). When an impersonation allowlist is active, groups are filtered to the allowlist before dispatch and omitted groups are shown in My Account (because Kubernetes rejects the entire request if even one `Impersonate-Group` is unauthorized).
  - **Audit extra:** `kubecove.io/subject` set to the verified OIDC subject so Kubernetes audit logs distinguish individuals even when sharing `kubecove:user`.

If an impersonated user has neither a real username nor any allowed groups, KubeCove sends no workload requests and shows the no-access helper screen. Because Kubernetes implicitly adds `system:authenticated` to impersonated users and having a group does not guarantee any RoleBindings, KubeCove also surfaces the helper screen when `SelfSubjectRulesReview` and namespace discovery show no inspectable access.

### Route 1: Direct OIDC ID token forwarding

Already implemented behind `--oidc-kubernetes-credentials <AUD>` ([ADR 0022](0022-oidc-server-sign-in.md)). Works across supported Kubernetes versions when the API server trusts the same OIDC issuer. KubeCove holds zero workload cluster privileges and users receive exact `kubectl` parity.

### Route 2: Impersonation

When the API server is not configured for OIDC, KubeCove authenticates to Kubernetes with its own ServiceAccount and sends `Impersonate-User`, `Impersonate-Group`, and `Impersonate-Extra-kubecove.io%2fsubject` headers matching `kubectl --as` / `--as-group`.

#### KubeCove's internal control client and ServiceAccount hygiene

- **Internal control client:** Both Route 1 and Route 2 need a dedicated internal Kubernetes client (using KubeCove's ServiceAccount) scoped strictly to watching/reading `users.kubecove.io`, creating empty `User` CRDs when `autoCreateUsers: true`, patching `users/status`, reading and writing `workspaces.kubecove.io` for the person the session belongs to, and running startup self-checks. This internal client is never reachable from user command dispatch.
  The workspace commands are the one exception to the last rule. They pass only the owner from the verified session, never one from the request.
- **Zero workload access on the SA:** KubeCove's own ServiceAccount holds no permissions on Pods, ConfigMaps, Secrets, workloads, or RBAC.
- **Kubeconfig hardening:** On the impersonation route, KubeCove clears any `as`, `as-groups`, or `as-user-extra` fields from the operator kubeconfig (because `kube-client` appends configured impersonation headers), rejects kubeconfig exec plugins, and disables the [ADR 0026](0026-cluster-access-by-intent.md) default-kubeconfig fallback for reads and streams.
- **Migration from existing manifest:** The repository currently ships [deploy/kubernetes/kubecove.yaml](../../deploy/kubernetes/kubecove.yaml) binding the built-in `view` role, and does not yet have a KubeCove Helm chart. Creating the Helm chart is new work; migrating an existing deployment to per-user mode requires removing the `view` binding before switching routes (the startup self-check refuses to start while `view` remains bound).

#### Default Helm deployment (matches `kubectl` as-is)

- **Behavior:** Whatever Kubernetes RBAC grants to the user's username and groups (reads, writes, exec, port-forward, Secrets, Helm releases) works immediately in KubeCove behind existing guarded-action confirmations ([ADR 0004](0004-guarded-cluster-operations.md), [ADR 0024](0024-resource-actions-review.md)).
- **Broad impersonation:** By default, KubeCove's impersonation `ClusterRole` allows impersonating users, groups, and `userextras/kubecove.io/subject` (with no `resourceNames` restriction on `userextras`, where `"*"` is matched literally). New OIDC groups work immediately as soon as they have Kubernetes `RoleBinding`s.
- **`system:*` protection:** KubeCove's Rust request layer unconditionally blocks impersonating any username or group starting with `system:` (including `system:masters`, `system:nodes`, `system:authenticated`, and `system:serviceaccount:*`) as well as ServiceAccount impersonation.
- **Constrained impersonation awareness (Kubernetes 1.36+):** Kubernetes RBAC matches verbs exactly or as a bare `*`; a partial wildcard such as `impersonate-on:user-info:*` grants nothing, and a bare `*` would also grant legacy `impersonate` (defeating constrained caps because 1.36+ falls back to legacy `impersonate` when constrained checks fail). Any constrained profile must therefore list every `impersonate-on:user-info:<verb>` explicitly (`get`, `list`, `watch`, `create`, `update`, `patch`, `delete`, `deletecollection`) and must never hold legacy `impersonate` or bare `*` via any binding. Note also that constrained `user-info` mode rejects only the `system:masters` group at the API server layer, not other `system:*` usernames or custom admin groups.

#### Documented Helm hardening options

The new Helm chart documents and supports two opt-in hardening controls for operators who want tighter blast-radius limits:

1. **Read-only deployment mode (`capabilities.readOnly: true`):**
   - **Where constrained impersonation is available (Kubernetes 1.36+ beta when enabled):** KubeCove's ServiceAccount holds `impersonate:user-info` (and zero legacy `impersonate` grants) plus explicit `impersonate-on:user-info:{get,list,watch}` rules:
     - **Core API group (`""`) resources are listed explicitly**, omitting `secrets`, `pods/exec`, `pods/attach`, `pods/portforward`, and `*/proxy` subresources. (Because RBAC has no deny rules and WebSocket exec arrives as `get` while Kubernetes runs the extra `create` check only on the impersonated user, `resources: ["*"]` on core would still allow a `cluster-admin` to exec or read Secrets.)
     - **Non-core API groups are listed explicitly** (never `apiGroups: ["*"]`, which re-includes core), with a Helm value (`capabilities.extraReadApiGroups`) for custom resource groups.
     - Explicit `impersonate-on:user-info:get` on discovery non-resource URLs (`/api`, `/api/*`, `/apis`, `/apis/*`, `/openapi`, `/openapi/*`, `/version`) and `impersonate-on:user-info:create` on `selfsubjectaccessreviews`, `selfsubjectrulesreviews`, `subjectaccessreviews`, and `selfsubjectreviews`.
     - Optional opt-ins: `capabilities.secrets: true` (documenting that Helm releases stored in Secrets are hidden when `secrets: false`), `capabilities.writes.namespaces: [dev, staging]`, `capabilities.exec`, and `capabilities.userManagement: true` (scoped strictly to `users.kubecove.io` in KubeCove's namespace; without `userManagement: true`, the Users UI is read-only in `readOnly` mode).
   - **Where constrained impersonation is unavailable (such as Kubernetes <= 1.35 or clusters with the feature gate disabled):** Kubernetes cannot enforce an impersonation cap. The Helm chart and docs state plainly that read-only enforcement there requires setting `impersonation.allowedGroups` to dedicated read-only groups (such as `kubecove:viewers`) rather than impersonating write-capable or admin groups.
2. **Explicit impersonation allowlist (`impersonation.allowedGroups` / `impersonation.allowedUsers`):**
   - Setting **either** list restricts **both** users and groups in RBAC so usernames cannot stay unrestricted `*` (when only `allowedGroups` is set, `allowedUsers` defaults to `["kubecove:user"]`; `kubecove:user` is always included in `allowedUsers` when group-only users are enabled).
   - The `userextras/kubecove.io/subject` rule omits `resourceNames` because Kubernetes treats `"*"` there as a literal name.
   - Helm template guards reject empty `resourceNames` lists when allowlist mode is enabled (because an empty `resourceNames` slice matches every name in RBAC).

### Route 3: Shared account / startup token

Preserved unchanged for single-account deployments, startup-token mode, and non-Kubernetes hosts. The UI explicitly indicates when the server is running in shared-credential mode.

### Startup and periodic self-checks

In per-user impersonation mode, KubeCove detects cluster capabilities and verifies before serving user requests (and periodically thereafter):

- Its own ServiceAccount cannot list Pods, ConfigMaps, or Secrets.
- Configured `users.defaultGroup`, `groupsPrefix`, and any Helm allowlist entries do not violate reserved-prefix rules (`system:`, `kubecove:` for `groupsPrefix`).
- When constrained mode (`capabilities.readOnly: true` or constrained impersonation profile) is configured: legacy `impersonate` is denied (`SelfSubjectAccessReview`), and `readOnly` caps deny `secrets`, `pods/exec`, and workload mutations.
- Positive impersonation probes verify `SelfSubjectReview` works for `kubecove:user`, a configured group (when allowlisted), and the `kubecove.io/subject` extra.

## Threat model and honest tradeoffs

| Threat | Mitigation |
| --- | --- |
| Signed-in user spoofs another identity | Identity comes strictly from the verified server session. Client-supplied `Impersonate-*` headers and user/group payload fields are stripped or rejected. |
| Bug drops session identity | Dispatch blocks locally before constructing a request; KubeCove's own ServiceAccount holds zero workload/Secret read permissions. |
| Email or display name changes / collides | Keyed solely on `(issuer, subject)`. |
| Provider returns `system:masters`, `" system:masters"`, or `kubecove:*` | Leading/trailing whitespace and control characters are rejected; `system:*` is hard-blocked in Rust (and `system:masters` is rejected by Kubernetes on 1.36+ constrained impersonation); `kubecove:*` is stripped before prefixing and blocked on final prefixed names. |
| User is blocked or removed from a group | Active sessions, watches, logs, exec terminals, port-forwards, and pending reviews terminate immediately (skipping reconnect grace). |
| Non-admin with `User` write access tries to escalate | `ValidatingAdmissionPolicy` requires the editor to hold `impersonate` on every username/group written to `User.spec`. |
| A `Cluster` points at a hostile server to collect a credential or ID tokens | Editors must be able to read the named Secret already. KubeCove never sends ID tokens to a registered cluster. |
| A hub admin assigns groups to gain access in another cluster | Assigned names count there only if its registration sets `useAssignedIdentity`. |
| KubeCove pod tries to grant itself access in `User` CRDs | KubeCove's own SA has no `update`/`patch` on `User.spec` and is restricted by the auto-create allowlist `ValidatingAdmissionPolicy`. **Qualification:** in default broad impersonation, a compromised pod token can impersonate a cluster admin to edit `User.spec` directly. |

### Honest pod-compromise tradeoff

If an attacker compromises the KubeCove server pod and steals its ServiceAccount token or in-memory tokens (bypassing KubeCove's Rust code):

| Deployment mode | What an attacker with pod compromise gets |
| --- | --- |
| Direct OIDC ID token forwarding | KubeCove's SA can access only `users.kubecove.io` and `workspaces.kubecove.io` in its own namespace (zero workload access). However, stolen in-memory ID and refresh tokens remain usable for the **provider's** refresh lifetime (not KubeCove's 12-hour session cap; `offline_access` can make this much longer). |
| Default broad impersonation (K8s <= 1.35 or 1.36+ uncapped) | Effectively `cluster-admin`: plain `impersonate *` reaches `system:masters` directly on <= 1.35, and uncapped constrained impersonation on 1.36+ still reaches privileged `system:*` users (such as controllers) and custom admin groups (such as `kubeadm:cluster-admins`). |
| Hardened Helm (`allowedGroups` + `readOnly: true` on 1.36+ constrained) | Only the listed groups/users, strictly capped to read-only (and no Secrets, exec, or proxies) by Kubernetes itself. |
| Multi-cluster hub (`ops`) with remote impersonation credentials | Every remote cluster whose impersonation credential is stored in `ops` shares the hub's compromise blast radius. The attacker can use each credential for whatever its account may impersonate there. Hardened caps in the remote cluster limit that. Future outbound Agent mode avoids stored credentials. |
| Shared account | Whatever the shared ServiceAccount can do. |

In both per-user modes the attacker can also read, change and delete everyone's saved workspaces. They hold names of clusters, namespaces and resources, port-forward targets and RBAC review notes, never resource contents or credentials.

Helm documentation must state these tradeoffs plainly so operators choose between zero-maintenance broad impersonation, allowlisted/read-only hardening, and direct OIDC token forwarding knowingly.

## Sessions, revocation, and code integration

- **Session identity slot:** Add an identity slot to `SessionScope` alongside `BearerSlot` with the same lifecycle states (`empty`, `active`, `closed`). A user Kubernetes client cannot be constructed outside a session; inner transport retries remain disabled ([ADR 0037](0037-session-revocation-and-action-authorization.md)).
- **Cache and review isolation:** Key client caches, live stores, watches, streams, and [ADR 0024](0024-resource-actions-review.md) review fingerprints by `EffectiveIdentity`.
  - **Direct OIDC forwarding:** Retain ADR 0024's exact-token binding so any refreshed ID token invalidates pending reviews (since the API server may map arbitrary claims).
  - **Impersonation mode:** A token refresh with an unchanged `EffectiveIdentity` does not disturb open views or pending reviews.
- **Watch sync and outage fail-closed:** New sessions bind only after the internal `User` watch cache completes initial sync, then re-verify the `User` record on bind. If the `User` watch disconnects or becomes unreadable beyond the group staleness cap, new sign-ins are refused and active sessions suspend fail-closed.
- **Immediate teardown (skipping reconnect grace):** Because Kubernetes authorizes long-lived streams (watches, logs, `pods/exec`, `pods/portforward`) only at stream open, KubeCove watches `users.kubecove.io` and inspects refreshed ID tokens. Add a dedicated revocation path in `Sessions` that **skips** the 5-minute reconnect grace window and terminates active streams, logs, exec terminals, and port-forwards **before** draining in-flight requests whenever:
  - `blocked: true` is set,
  - the `User` CRD is deleted (document that blocking requires keeping the `User` object with `blocked: true`, because deleting it while `autoCreateUsers: true` allows a clean object on next sign-in),
  - `signInsNotBefore` advances past the user's **sign-in time** (or JWT `iat` for Cloudflare Access), revoking the underlying auth credential itself so an old cookie cannot open a new session (future timestamps block all sign-ins issued prior to that time; the Users UI warns against setting future timestamps), or
  - the user's `EffectiveIdentity` changes.
- **Self-service "Sign out everywhere":** Handled directly in server memory by revoking all active auth credentials and sessions belonging to that `(issuer, subject)` on the single replica, requiring no write permission on `User.spec`.
- **Token refresh and group freshness:** Extend in-memory refresh and the 12-hour sign-in cap from [ADR 0022](0022-oidc-server-sign-in.md) to impersonation mode, scheduled to satisfy a configurable max group staleness window (default 15 minutes when refresh tokens are issued). Distinguish "refreshed token absent or omits groups claim" from "explicitly empty groups": retry transient/omitted refreshes and suspend access (fail closed) once the staleness limit or token expiry is reached.
- **Refusal clarity:** In `readOnly` cap mode, UI action availability checks both the user's `SelfSubjectAccessReview` and KubeCove's cap, and error states distinguish "denied by your Kubernetes RBAC" from "disabled by this KubeCove deployment's read-only cap".
- **MCP and Argo CD:** `--mcp` is refused alongside per-user impersonation ([ADR 0028](0028-read-only-mcp-server.md)) until per-user MCP authentication has its own ADR. Connected Argo CD keeps its identity-namespaced credential store ([ADR 0021](0021-file-credential-store-without-keyring.md)); tunnels run under the session's Kubernetes identity.
- **UI surfaces (web and GPUI desktop with shared parity scenarios):**
  - **My Account:** active Kubernetes username (`SelfSubjectReview` on Route 1; `EffectiveIdentity` on Route 2), effective groups, ignored/overage OIDC claims, active sessions, and "Sign out everywhere".
  - **Waiting / no-access screen:** distinguishes `autoCreateUsers: false` ("Ask an admin to create your user" with deterministic name, issuer, and subject) from zero matching RBAC/groups (with actionable hints for OIDC groups claim, `User` CRD assignment, or Helm `users.defaultGroup`).
  - **Users (for admins):** list waiting, active, and blocked `User` CRDs; assign `kubecove:*` groups, block/unblock, and force sign-out everywhere (each guarded by confirmation).

## Multi-cluster and future in-cluster Agent mode

Server-side personal kubeconfig uploads are removed from scope. The native GPUI desktop client continues to support local kubeconfigs directly, and remote desktop clients connect over KubeCove's server transport.

Multi-cluster deployments (for example, KubeCove running in an `ops` cluster managing `primary` and `fallback` clusters) come in two layers behind one `Cluster` transport abstraction:

1. **Direct `Cluster` registration in the hub (`ops`) cluster (implemented):** Operators register remote clusters as `Cluster` resources in `ops` (Argo CD model), as described under [Registered clusters](#registered-clusters). No agent runs in the remote cluster, so `ops` must reach its API server.
2. **Optional in-cluster Agent mode (next):** A lightweight KubeCove agent deployed inside remote clusters (`primary`, `fallback`) that connects outbound to `ops` and executes under the exact same per-user identity and RBAC contract. This solves two distinct needs:
   - **Network reachability:** Remote clusters behind NAT or firewalls without exposing their Kubernetes API servers to `ops` or storing remote impersonation credentials in `ops`.
   - **Transport optimization:** Running the agent right beside each cluster's Kubernetes API lets it watch, filter, strip heavy metadata (such as `managedFields`), and stream compact deltas over one fast WebSocket/transport to both the browser UI and remote GPUI desktop clients, instead of sending raw Kubernetes payloads over WAN or mobile links.

## Registered clusters

This is the security contract for direct registration, decided 2026-12-25. It applies to the impersonation route.

- **Impersonation only:** KubeCove signs in to a registered cluster with one credential of its own and impersonates the person. It never sends a person's ID token to a registered URL, where whoever runs that server could replay it. Token forwarding to registered clusters would need its own decision on audiences.
- **Identity:** The username and groups from the sign-in provider count in every registered cluster. What KubeCove assigns (`User.spec.kubernetesUsername`, `User.spec.groups` and `users.defaultGroup`) counts only where the registration sets `useAssignedIdentity: true`. By default, whoever may edit users in the hub therefore gives nobody access elsewhere. A person who has only assigned access gets a refusal that names the reason. The groups prefix, allowlist, reserved names, audit subject and read-only cap apply everywhere.
- **What a registration can express:** An `https://` URL without credentials, query or fragment, the certificate authority, an optional TLS server name and the name of one Secret. The authority is required, and KubeCove trusts no other for that cluster. There is no field for exec plugins, legacy auth providers, file paths, proxies, insecure TLS or impersonation. The server refuses a registration with unknown fields. From the Secret it reads only `token`, or `tls.crt` and `tls.key`.
- **Secret access:** The chart grants KubeCove's own account `get` on the Secrets in `registeredClusters.credentialSecrets` by name, never `list` or a wildcard. No command reaches the credential, and errors and logs never contain it. A problem with a registered cluster never quotes what its server answered. This is a new exception to the internal control client's scope: it also lists `clusters.kubecove.io` and reads these Secrets.
- **Writing registrations is privileged:** A `Cluster` decides where a credential goes. A `ValidatingAdmissionPolicy` requires the editor to hold `get` on the named Secret, so a registration cannot reveal a credential to someone who could not read it anyway.
- **Checks before use:** A registered credential must pass the self-check that the server's own account passes: no access to workloads, working impersonation of every allowed group and, with `capabilities.readOnly`, the cap enforced by that cluster. The check repeats every ten minutes and before a replaced credential is used. A failure makes only that cluster unavailable. While an API server does not answer, the last result for the same credential stands.
- **Withdrawal:** KubeCove reads the registrations every 30 seconds. Checks of clusters that do not answer can delay the next read to about 80 seconds, with up to 64 registered clusters. When a registration is changed, deleted or fails its check, clients for it stop at once and the sessions that used it end, so open streams end too. Other sessions stay open. Renewing a credential ends nothing. To stop new requests without that delay, delete the ServiceAccount or its token in the remote cluster. The next check then ends open streams, unless the registration is deleted first.
- **Names:** The `Cluster` name is the context name in both clients. A registration cannot take the name of the hub's own context. A cluster registered later under the same name inherits no session, review or remembered Argo CD token.

`remoteCluster: true` makes the chart install only the impersonating account, with the same RBAC profiles, in the cluster to register.

## Saved workspaces

In both per-user modes, KubeCove keeps each person's saved workspaces as `workspaces.kubecove.io` objects in its own namespace. Clients keep them locally in every other mode, and where the custom resource definition is missing.

- **Ownership:** The object name is a hash of the `User` name and the workspace ID. `spec.user` and `spec.id` cannot change. An owner reference with the `User`'s UID lets Kubernetes delete the workspaces with the `User`, and a `User` created again inherits nothing. The server takes the owner from the verified session and refuses people without current access.
- **Written by KubeCove's own account:** Otherwise every person would need write access in KubeCove's namespace, and RBAC cannot limit a person to their own objects. People get no permission on the resource. Whoever may read or write it directly can read or change everyone's workspaces, so never aggregate it into `view`, `edit` or `admin`. A workspace grants nothing: Kubernetes still authorizes each person's own requests.
- **Content:** `spec.document` is the JSON that the web client saves. The server reads its ID and name and stores the rest as is, so clients of different versions can share it. Clients validate it before use. A document is at most 64 KiB, and a person has at most 100. Parallel requests can exceed that count slightly.
- **Concurrent changes:** A client sends the fields it changed, and their stored values that it started from. The server merges them with the stored one per top-level field. The last writer wins for the edit time and recent items. If two clients changed another field, the server saves nothing and returns the stored document, and the client shows it with a notice. A deleted workspace is not created again by a late change.
- **Clients:** A client never writes workspaces from the server to local storage and drops them when the session ends or the person changes. If they cannot be loaded, the web client says so and saves new ones in the browser meanwhile. Workspaces from before sign-in are never uploaded by themselves. The web client offers to copy the browser's own workspaces.

## Verification plan

Before marking implementation complete, run automated boundary and adversarial tests on the disposable Kind lab with a local generic OIDC provider. Cover the [full cluster matrix](0011-rolling-kubernetes-support.md) and retain the 1.34 and 1.35 runs for the older impersonation path. Run shared web and GPUI parity scenarios for all user-facing views.

1. **Identity isolation:** Spoofed `Impersonate-*` headers and body fields are ignored; two users with identical display names/emails get separate deterministic `User` CRDs and isolated caches/streams/reviews; duplicate/mismatched `(issuer, subject)` CRDs fail closed; cross-session stream/exec/forward/review IDs are rejected.
2. **`system:*`, whitespace, and `kubecove:*` hardening:** OIDC claims returning `system:masters`, `" system:masters"`, `system:nodes`, `system:serviceaccount:*`, `kubecove:viewers`, control characters, non-ASCII values, or wrong case are dropped or rejected; `groupsPrefix: "kubecove:"` is rejected at startup.
3. **Fail-closed guarantees:** Clearing the session identity slot aborts reads/watches/exec locally; KubeCove's own ServiceAccount token cannot list Pods, ConfigMaps, or Secrets or mutate `User.spec`; kubeconfig `as` overrides and exec plugins are rejected; default-kubeconfig fallback is disabled.
4. **Creation, escalation, and onboarding modes:** `autoCreateUsers: true` creates an empty `User` CRD guarded by the allowlist `ValidatingAdmissionPolicy`; human `User` edits fail the escalation `ValidatingAdmissionPolicy` when the editor lacks `impersonate` on target values; `autoCreateUsers: false` creates nothing and renders the admin-onboarding screen; zero-group users fail closed with the helper screen unless `users.defaultGroup` is explicitly set.
5. **Immediate revocation:** Setting `blocked: true`, deleting a `User` CRD, advancing `signInsNotBefore` (rejecting old cookies from opening new sessions), clicking "Sign out everywhere", or removing an OIDC group closes active watches, logs, exec terminals, port-forwards, and pending reviews immediately (skipping the 5-minute grace window) and clears stale UI rows.
6. **Helm hardening profiles:** `capabilities.readOnly: true` on Kubernetes 1.36+ rejects mutations, WebSocket `pods/exec` by a `cluster-admin`, `*/proxy`, and Secrets (verifying legacy `impersonate` is denied); `impersonation.allowedGroups` filters unlisted groups cleanly and restricts usernames too; invalid Route 1 + `readOnly`/`defaultGroup`/allowlist combinations fail at startup.
7. **Cluster registration:** With two API servers, a person reaches the second one as themselves. Assigned groups count there only after its registration asks for them. An over-privileged, missing, unlisted or untrusted credential is refused. Changing or deleting a registration ends the sessions that used it and no others.
8. **Regressions:** Direct OIDC token forwarding (including personal bindings without OIDC groups and ADR 0024 review invalidation on refresh), shared-account mode, and startup-token mode continue to pass unchanged.

## Build order

1. Generic OIDC scopes + groups claim parsing, `User` CRD (with deterministic naming and admission policies), `autoCreateUsers` toggle, fail-closed + `users.defaultGroup`, waiting/helper screens, blocking, and "My Account" / "Users" UI (with GPUI remote parity).
2. `EffectiveIdentity` binding in `SessionScope`, immediate revocation teardown skipping reconnect grace, and watch-outage fail-closed handling (improving existing direct OIDC forwarding as well).
3. Impersonation route (default broad `kubectl`-matching mode, internal control client separation, kubeconfig hardening, startup self-checks, and adversarial Kind lab tests from the [verification plan](#verification-plan)).
4. New KubeCove Helm chart and operator docs (`capabilities.readOnly: true` with explicit 1.36+ constrained impersonation rules, optional `capabilities.userManagement`, optional `impersonation.allowedGroups`/`allowedUsers`, `users.defaultGroup`, and migration from `deploy/kubernetes/kubecove.yaml`).
5. Durable per-user `Workspace` CRDs owned by `User`, as described under [Saved workspaces](#saved-workspaces).
6. Multi-cluster security gate and direct `Cluster` registration in the hub cluster, as described under [Registered clusters](#registered-clusters), followed by optional in-cluster Agent mode and delta-compressed transport for web and remote GPUI desktop clients.

## Sources

- [Kubernetes user impersonation](https://kubernetes.io/docs/reference/access-authn-authz/user-impersonation/)
- [Kubernetes RBAC](https://kubernetes.io/docs/reference/access-authn-authz/rbac/)
- [Kubernetes authentication](https://kubernetes.io/docs/reference/access-authn-authz/authentication/)
- [Kubernetes ValidatingAdmissionPolicy](https://kubernetes.io/docs/reference/access-authn-authz/validating-admission-policy/)
- [OIDC Core 1.0](https://openid.net/specs/openid-connect-core-1_0.html)
- [Argo CD declarative cluster management](https://argo-cd.readthedocs.io/en/stable/operator-manual/declarative-setup/#clusters)
- [Headlamp OIDC authentication](https://headlamp.dev/docs/latest/installation/in-cluster/oidc/)
