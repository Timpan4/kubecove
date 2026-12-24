# ADR 0043: Argo CD selective sync, source revisions and destructive options

## Status

Proposed on 2026-12-23. Decision 2 is settled: on 2026-12-24 the owner chose to name the switch **Replace** and to offer no force. Everything else here is not accepted and needs the other decisions under [Owner decisions](#owner-decisions).

If accepted, it extends [ADR 0013](0013-argocd-connected-inspection-and-operations.md). Its transport, session and credential rules stay in force.

## Context

Operators need to sync part of an Application, choose a revision for one source of a multi-source Application, and see what a destructive option will do before they use it. They also need to know why Argo CD refuses a rollback when automated sync is on.

The lab pins Argo CD **v3.5.5** through chart `argo-cd` 10.10.5 in `e2e/harness/platform.ts`. ADR 0013 names v3.4.5, and issue #937 links the 3.4 documentation. This ADR uses v3.5.5. The server `Sync` and `Rollback` handlers differ between the two versions only in the sync window call and the local manifest check, and neither affects this design.

Claims cite the 3.5 documentation. Where the documentation is silent, they cite v3.5.5 source. Nothing here was run against a live Argo CD server.

### What ships today

| Capability | Today |
| --- | --- |
| Sync with Application defaults | Both transports |
| One revision override, prune, dry run and **Force / replace** | Both transports, after typing the Application name |
| Rollback to a history entry | Connected only |
| Resource selection | The request model has `resources`, but both clients always send an empty list |
| Revision per source, separate force and replace | Not available |
| List of objects to prune, skipped hooks, history effect in the review | Not shown |

Reading the shipped code against v3.5.5 also found five defects. This ADR depends on their fixes, but the fixes restore behavior ADR 0013 already promises and need no new decision:

1. **Wrong Application namespace.** Connected sync sends `appNamespace` and `project` in the query string. The sync route [reads only the body](https://github.com/argoproj/argo-cd/blob/v3.5.5/pkg/apiclient/application/application.pb.gw.go#L1084-L1117), so the server falls back to its own namespace. For an Application in another namespace, the request fails or reaches an Application with the same name in the server's namespace.
2. **Sync options are dropped.** KubeCove always sends `syncOptions: {"items": []}`. A present value [replaces the Application's own options](https://github.com/argoproj/argo-cd/blob/v3.5.5/server/application/application.go#L2121-L2132), so settings such as `ServerSideApply=true`, `CreateNamespace=true` and `Prune=false` are ignored. The Kubernetes transport has the same effect, because the controller reads options only from the operation.
3. **Force does not force.** KubeCove sends `Force=true` and `Replace=true` as sync options. Argo CD reads `Force=true` only from a [resource annotation](https://argo-cd.readthedocs.io/en/release-3.5/user-guide/sync-options/#force-sync). An operation is forced through its [sync strategy](https://github.com/argoproj/argo-cd/blob/v3.5.5/pkg/apis/application/v1alpha1/types.go#L1651-L1662). Today's option therefore replaces without force.
4. **Revision is ignored for several sources.** For a multi-source Application, the server ignores `revision`, while the review shows it as if it applied.
5. **Recorded-sync retry refuses operations Argo CD recorded.** Argo CD stores `source`, or `sources` and `revisions`, in the operation. `recorded_sync_payload` rejects those fields.

## Decision

KubeCove adds selective sync, revisions per source, and separate prune, replace and force choices to the existing reviewed sync. No new command is needed. Local manifests, arbitrary sync options, exclusion patterns, label selectors, `apply` strategy and spec edits stay unavailable.

### Request fields

Rust builds both payloads from typed fields. The client never supplies a payload, and Rust rejects a request that contains `syncPayload`.

| Choice | Connected: `POST /api/v1/applications/{name}/sync` | Kubernetes: `operation.sync` |
| --- | --- | --- |
| Scope | `appNamespace` and `project` in the body | The object's own namespace |
| Selected resources | `resources: [{group, kind, namespace, name}]` | Same |
| One source | `revision` | `revision` |
| Several sources | `revisions` and `sourcePositions` | Not available |
| Prune | `prune` | `prune` |
| Dry run | `dryRun` | `dryRun` |
| Replace | `Replace=true` in `syncOptions.items` | Not available |
| Force | `strategy: {"hook": {"force": true}}` | Not available |
| Other options | The Application's own, in `syncOptions.items` | The Application's own, in `syncOptions` |
| Automatic retry | Omitted. The server uses the Application's policy. | `operation.retry`, copied from the Application's policy |

Field rules:

- `syncOptions` is omitted in a Connected request unless Replace changes the list. Rust then sends the Application's full list with `Replace=true` added. The review shows the effective list.
- `sourcePositions` starts at 1 and holds JSON numbers. The published OpenAPI file says strings, but Argo CD's gateway uses [Go's standard JSON decoder](https://github.com/argoproj/argo-cd/blob/v3.5.5/util/grpc/json.go), which rejects a string here.
- `revisions` and `sourcePositions` always have equal length. The server [indexes one by the other](https://github.com/argoproj/argo-cd/blob/v3.5.5/server/application/application.go#L2212-L2217) without a length check. Rust also rejects duplicate and out-of-range positions.
- Rust sends only the positions the user changed. Argo CD resolves every other source to its [configured revision](https://github.com/argoproj/argo-cd/blob/v3.5.5/server/application/application.go#L2442-L2460). The review still lists all of them.
- A selector always includes the namespace of a namespaced resource. Argo CD treats a missing one as [any namespace](https://github.com/argoproj/argo-cd/blob/v3.5.5/pkg/apis/application/v1alpha1/types.go#L1396-L1402). Rust accepts only identities in the current managed-resource list.
- `hook` is the strategy Argo CD uses by default. KubeCove names it only to carry `force`.

### Selective sync

The user selects resources from the managed-resource list. "All resources" is a separate choice. Selecting every row stays a selective sync, because the two behave differently.

Argo CD [documents](https://argo-cd.readthedocs.io/en/release-3.5/user-guide/selective_sync/) two consequences, and the review states both:

- **Hooks do not run.** That includes `PreSync` migrations and `PostSync` checks. The review names the hooks when the inspection reports them. Otherwise it says "Hooks are skipped. This Application's hooks could not be listed."
- **No history entry is recorded.** The sync cannot be a rollback target, and the newest history entry no longer describes everything that runs.

The Application can stay OutOfSync afterwards. That is expected and is not reported as a failure. The review also says that unselected dependencies, such as a ConfigMap used by a selected Deployment, are not applied.

`ApplyOutOfSyncOnly=true` is a different feature that [still runs hooks and records history](https://argo-cd.readthedocs.io/en/release-3.5/user-guide/sync-options/#apply-resources-outofsync-only). KubeCove does not describe it as selective sync.

### Revisions per source

Each source has its own row with position, name, repository, path or chart, configured revision and requested revision. A source used only for Helm values through `ref` is labelled that way, because changing it changes another source's output.

- **An override is temporary.** It does not change the Application. The next ordinary sync returns to the configured revision, and the Application is normally OutOfSync until then.
- **Automated sync blocks an override.** The server refuses a different revision unless the operation is a dry run. Rust refuses it in the review and offers the [source revert](#rollback-and-automated-sync).
- **Argo CD can require more permission.** With [`application.sync.requireOverridePrivilegeForRevisionSync`](https://argo-cd.readthedocs.io/en/release-3.5/operator-manual/rbac/#the-override-action), an override needs the `override` action. A client cannot read that setting, so the review says that Argo CD can still refuse. Rust asks `account/can-i` for `sync` and `override` and shows the answers.
- **The comparison is for another revision.** Differences and the prune list describe the revision Argo CD last compared. With an override, the review says they can differ.

### Prune, replace and force

Each option is off by default, separate, and named with its effect. The one exception is the shipped default that follows `syncPolicy.automated.prune`. Any of the three requires the typed Application name, as today.

| Option | Effect the review states |
| --- | --- |
| Prune | Deletes the listed objects. The review names each one that Argo CD marks as requiring pruning within the selection. |
| Replace | Uses `kubectl replace` or `create`. Argo CD [warns](https://argo-cd.readthedocs.io/en/release-3.5/user-guide/sync-options/#replace-resource-instead-of-applying-changes) that resources can be recreated, which can cause an outage. |
| Force | Allows Argo CD to delete and recreate a resource that cannot be updated in place. Its Pods stop. |
| Replace and Force | Deletes and recreates every selected resource, or every resource in a full sync. Custom Resource Definitions and Namespaces are [updated instead](https://github.com/argoproj/argo-cd/blob/v3.5.5/gitops-engine/pkg/sync/sync_context.go#L1418-L1434). |

More rules:

- Prune does nothing when no object requires pruning. The review says so.
- `Prune=false` keeps an object, and `Prune=confirm` [holds the operation](https://argo-cd.readthedocs.io/en/release-3.5/user-guide/sync-options/#resource-pruning-with-confirmation) until someone confirms in Argo CD. The review shows either one when it can read it. KubeCove does not write the confirmation annotation.
- PersistentVolumeClaims, Namespaces and Custom Resource Definitions in the prune list are listed first with "Deleting this can delete data."
- An incomplete managed-resource list blocks Prune, because the review cannot name what would be deleted.
- The Argo CD server can [disable Replace](https://argo-cd.readthedocs.io/en/release-3.5/operator-manual/server-commands/argocd-server/). Rust reads `syncWithReplaceAllowed` from the server settings and locks the option with that reason.
- An option that the Application or a resource annotation already sets applies even when the user leaves it off. The review shows it as "Set by the Application" or "Set by the resource".

A dry run is itself an Argo CD operation. It applies nothing and records no history, but it replaces the last operation result shown for the Application. The review does not call it a preview, and a successful one does not confirm a later sync.

### Rollback and automated sync

Argo CD [does not allow rollback](https://argo-cd.readthedocs.io/en/release-3.5/user-guide/auto_sync/#automated-sync-semantics) while automated sync is on. A rollback deploys an old revision without changing the source, so automated sync would deploy the current source again. Automated sync counts as on when `syncPolicy.automated` exists and `enabled` is not `false`.

Rust refuses the review in that case, before contacting Argo CD: "Automated sync is on, so Argo CD would undo a rollback. Revert the change in the source instead." KubeCove does not offer to turn automated sync off, because that edits the spec and an ApplicationSet can turn it on again.

**Source revert** opens a read-only panel for the chosen history entry. For each source it shows the repository, path or chart, configured revision, currently applied revision and the revision in that entry, with copy buttons. The text depends on the source:

- **Branch:** revert the commits between the two revisions on that branch.
- **Tag, commit or chart version:** set the earlier `targetRevision` where the Application is declared.
- **Generated Application:** change the generator or template of the ApplicationSet it names.

KubeCove writes nothing to Git. That belongs to #884. Selective syncs are missing from history, so the panel says that the entries might not describe every running object.

When rollback is allowed, its review adds two facts from the [v3.5.5 handler](https://github.com/argoproj/argo-cd/blob/v3.5.5/server/application/application.go#L2302-L2315): it uses the `apply` strategy, so hooks do not run, and it uses the Application's sync options as they are now, not as they were then.

### Transport support

| Operation | Connected | Kubernetes |
| --- | --- | --- |
| Selective sync, prune, dry run | Yes | Yes |
| Revision override, one source | Yes | Yes, as shipped, with the checks below |
| Revisions per source | Yes | No |
| Replace, force | Yes | No |
| Rollback | Yes | No, unchanged |
| Source revert panel | Yes | Yes |

A patch to `operation` skips every check in the Argo CD API server: its RBAC, the `override` permission, the Replace switch, the automated sync rule and the check for a running operation. Rust can repeat some of those but cannot read Argo CD's RBAC decision or the Replace switch, so the riskier choices need Connected transport. Removing Replace from the Kubernetes transport withdraws part of a shipped option.

For the Kubernetes transport, Rust refuses the review and the execution when:

- `operation` is set, or the last operation is `Running` or `Terminating`. A merge patch would otherwise mix two requests.
- A revision override is requested while automated sync is on.
- A [sync window](https://argo-cd.readthedocs.io/en/release-3.5/user-guide/sync_windows/) denies manual sync. The controller would keep the operation and start it when the window opens, long after the review. If a window cannot be evaluated, the review says that this can happen.
- The Application is being deleted.

The review keeps today's statement that Kubernetes authorized the request and Argo CD RBAC was not evaluated.

### What the review shows

In this order:

1. Action, transport, context, Application, namespace, project, destination and Argo CD connection.
2. Scope: all resources, or each selected resource with a count such as "3 of 41".
3. Every source with its configured and requested revision.
4. Objects to be deleted, and the effect of Replace and Force.
5. Skipped hooks and the history effect.
6. Effective sync options and where each comes from.
7. Automated sync state, sync window and permission answers, including anything unknown.
8. If an ApplicationSet or parent Application owns this one, that it can overwrite changes.

### Stale review rules

The existing five-minute, single-use session stays. Execution reads the Application again and sends nothing if any of these changed since the review:

- Application UID, `resourceVersion` or project
- Connection, its generation or its instance
- User session, workspace, source or context
- Transport
- Permission, automated sync state, sync window or the Replace switch
- For a selection or prune: a selected resource, or the set of objects that require pruning

A controller status update also changes `resourceVersion`, so a busy Application can need a second review. That is safer than deciding which changes matter.

The Connected sync endpoint has no version precondition, so a change can still land between Rust's last read and the server's own read. Rust compares the `operation.sync` returned by the server with the reviewed request. A difference is reported as "Argo CD accepted a different operation than the one reviewed" and tracked as the operation that was accepted. The Kubernetes patch carries `uid` and `resourceVersion`, so the API server rejects that race.

## Evidence after the action

The operation uses the shared recovery contract in `rust/crates/models/src/recovery.rs`. Rust takes a `RecoverySnapshot` before the write, submits once, and the client polls `get_recovery_report` with `RecoveryAction::ArgoSync` or `ArgoRollback`. No second tracking path is added.

| Stage | Confirmed when | Not enough |
| --- | --- | --- |
| Accepted | The server returned the operation, or the patch succeeded | A sent request |
| Acknowledged | `operationState.startedAt` differs from the snapshot and `operationState.operation.sync` matches the request | Any running operation |
| Finished | That operation has phase `Succeeded`. `Failed` and `Error` fail the stage. | A phase from the snapshot |
| Revision | `operationState.syncResult` names the intended revision for every source | `status.sync.revision`, which is what Argo CD compared |
| Workload | Each workload in scope runs what was delivered, and its Pods are ready | Application health, or a Ready condition from before |

For a selective sync, the Revision message says "for the 3 selected resources". The Workload stage covers only selected workloads, and is `NotApplicable` if none was selected. A dry run has neither stage and can only reach `Completed`. Another operation in its place gives `Superseded`. Workloads on a cluster that the current context does not serve are `Unknown`.

Per-resource results come from `operationState.syncResult.resources`. The contract has no field for them yet, so it needs two additive changes:

```rust
// RecoveryRequest
/// The reviewed selection. Empty means every resource.
#[serde(default)]
pub resources: Vec<DeliveryObjectRef>,

// RecoveryReport
#[serde(default)]
pub resources: Vec<RecoveryResourceResult>,

pub struct RecoveryResourceResult {
    pub object: DeliveryObjectRef,
    pub hook: bool,
    pub outcome: RecoveryResourceOutcome,
    /// Argo CD's message, redacted and shortened.
    pub message: Option<String>,
}

pub enum RecoveryResourceOutcome {
    Synced, SyncFailed, Pruned, PruneSkipped,
    /// A hook's own phase.
    HookRunning, HookSucceeded, HookFailed,
    /// Reviewed, but absent from the result.
    NotReported,
}
```

`Synced` means that Argo CD applied the object, not that it works. Resource results and workload health are therefore shown separately, and one failed resource is visible even if every workload is healthy. A selected resource with `NotReported` prevents a `Recovered` verdict.

A timeout or lost connection after the request was sent is unconfirmed. KubeCove never sends it again. The report can still find the operation by comparing with the snapshot.

## Implementation contract

```rust
pub struct ArgoSourceRevision {
    /// Starts at 1, in `spec.sources` order.
    pub position: u32,
    pub revision: String,
}

// ArgoOperationRequest, additive
pub source_revisions: Vec<ArgoSourceRevision>,
pub replace: Option<bool>,
// `force` now means the sync strategy's force only.

// ArgoOperationPreflight, additive
pub sync_review: Option<ArgoSyncReview>,

pub struct ArgoSyncReview {
    pub selected: Vec<ArgoManagedResource>,
    pub total_resources: usize,
    pub sources: Vec<ArgoSyncSourceReview>,
    pub prune: Vec<ArgoPruneReview>,
    /// `None` when the hooks could not be listed.
    pub skipped_hooks: Option<Vec<ArgoManagedResource>>,
    pub records_history: bool,
    pub options: Vec<ArgoEffectiveOption>,
    pub automated: bool,
    /// Limits of this review, such as an unread sync window.
    pub notices: Vec<String>,
}

pub struct ArgoSyncSourceReview {
    pub position: u32,
    pub name: Option<String>,
    pub repo_url: String,
    pub path_or_chart: Option<String>,
    pub reference: Option<String>,
    pub configured_revision: String,
    pub requested_revision: String,
}

pub struct ArgoPruneReview {
    pub resource: ArgoManagedResource,
    pub rule: ArgoPruneRule,
}

pub enum ArgoPruneRule { Delete, Keep, NeedsConfirmation, Unknown }

pub struct ArgoEffectiveOption {
    pub option: String,
    pub origin: ArgoOptionOrigin,
}

pub enum ArgoOptionOrigin { Application, Resource, Request }
```

`ArgoManagedResource` values in a review carry identity only, never `targetState` or `liveState`. The stored session keeps the same rule, so no manifest or Secret data reaches the credential store. Changes go in `operations/payload.rs`, `operations/validation.rs` and a new `operations/sync_review.rs`. The sync window check reuses the evaluator in `delivery/argo/sync_windows.rs`.

## Failure modes

| Case | Expected outcome |
| --- | --- |
| Selected resource left the Application after review | Refused. Zero writes. |
| An object became prunable after review | Refused. Zero writes. |
| Automated sync turned on after an override or rollback review | Refused. Zero writes. |
| `spec.sources` reordered after review | `resourceVersion` differs, so refused. |
| Duplicate, zero or out-of-range source position, or unequal lists | Refused by Rust. Never sent. |
| Same Application name in another namespace | The body names the namespace. Only the reviewed Application is reached. |
| Argo CD denies `sync` or `override`, or disables Replace | Argo CD's refusal is shown. The transport is never switched. |
| Another operation starts first | Connected: the server refuses. Kubernetes: the patch conflicts. Nothing is overwritten. |
| Connection lost after acceptance | Unconfirmed, then tracked. At most one submission. |
| Controller offline | Accepted is confirmed and Acknowledged stays `Waiting`. Old health is never success. |
| Prune waits for confirmation in Argo CD | Finished stays `Waiting`, and the message names the reason. |
| One of several resources fails | That resource is named. Finished fails, whatever the workload health. |
| Selective sync succeeds and the Application stays OutOfSync | Success for the selection. No claim about the rest. |

## Verification

Payload tests compare exact JSON for each row of the request table, including the omitted `syncOptions` and numeric positions. Each failure mode gets a focused test. Shared parity scenarios cover selection, source revisions, each destructive option, the blocked rollback and the source revert panel in both clients.

The Kind lab must prove these against v3.5.5, because they rest on documentation and source reading:

- A selective sync skips a `PreSync` hook and adds no history entry.
- Two sources sync at two chosen revisions.
- Rollback is refused while automated sync is on.
- Force recreates a Deployment with a changed immutable selector.
- The Application's `ServerSideApply=true` survives a sync from KubeCove.
- An Application outside the server's namespace is synced instead of its namesake.

## Alternatives considered

- **All options on the Kubernetes transport.** It would work without an Argo CD login, but it bypasses the `override` permission and the Replace switch that an Argo CD administrator set.
- **No Kubernetes transport for selective sync.** Safer in one respect, but it already runs a full sync, which has a wider effect.
- **Turn automated sync off, roll back, then turn it on.** It takes three writes, can stop halfway and redeploys the bad revision at the end.
- **Keep one Force / replace switch.** The two options have different effects, and today's label promises one that does not happen.

## Owner decisions

1. Add selective sync and revisions per source as described. Recommended: yes.
2. Split Force / replace into two options. Recommended: yes. **Decided on 2026-12-24:** the switch is named **Replace**, sends only `Replace=true`, and no force is offered. Everything about Force under [Decision](#decision) is therefore on hold. These consequences in v3.5.5 belong to the choice:
   - **Force with Replace deletes and recreates every synced resource, PersistentVolumeClaims included.** [`sync_context.go` lines 1400 to 1434](https://github.com/argoproj/argo-cd/blob/v3.5.5/gitops-engine/pkg/sync/sync_context.go#L1400-L1434) exempts only Custom Resource Definitions and Namespaces, which it updates, and creates a resource that does not exist yet. [`resource_ops.go` lines 621 to 623](https://github.com/argoproj/argo-cd/blob/v3.5.5/gitops-engine/pkg/utils/kube/resource_ops.go#L621-L623) turns force into kubectl's forced deletion, and [kubectl `replace.go` lines 264 to 266](https://github.com/kubernetes/kubectl/blob/v0.36.1/pkg/cmd/replace/replace.go#L264-L266) then deletes the object before it creates the new one.
   - **Force without Replace fails with `ServerSideApply=true`.** [`resource_ops.go` line 485](https://github.com/argoproj/argo-cd/blob/v3.5.5/gitops-engine/pkg/utils/kube/resource_ops.go#L485) passes force on, and [kubectl `apply.go` lines 399 to 401](https://github.com/kubernetes/kubectl/blob/v0.36.1/pkg/cmd/apply/apply.go#L399-L401) refuses `--force` with server-side apply. With Replace, Argo CD does not apply at all, so the first consequence holds there too.
3. Limit Replace, Force and revisions per source to Connected transport. Recommended: yes. This removes the shipped Replace option from the Kubernetes transport.
4. Refuse a Kubernetes sync that a sync window denies, instead of queueing it. Recommended: refuse.
5. Offer a read-only source revert when automated sync blocks rollback, without an option to turn automated sync off. Recommended: yes.
6. Use v3.5.5 as the reference version and update ADR 0013. Recommended: yes.

Until these are accepted, KubeCove keeps the options listed under [What ships today](#what-ships-today). The five defects can be fixed without them, except that the Force fix follows decision 2.

## Consequences

An operator can recover one workload without redeploying a whole Application, and sees beforehand what will be deleted, recreated or skipped. Reviews need more reads and are refused more often on busy Applications. The Kubernetes transport stays a narrower fallback.

## References

- Argo CD 3.5: [selective sync](https://argo-cd.readthedocs.io/en/release-3.5/user-guide/selective_sync/), [multiple sources](https://argo-cd.readthedocs.io/en/release-3.5/user-guide/multiple_sources/), [sync options](https://argo-cd.readthedocs.io/en/release-3.5/user-guide/sync-options/), [automated sync](https://argo-cd.readthedocs.io/en/release-3.5/user-guide/auto_sync/), [sync phases and waves](https://argo-cd.readthedocs.io/en/release-3.5/user-guide/sync-waves/), [sync windows](https://argo-cd.readthedocs.io/en/release-3.5/user-guide/sync_windows/), [RBAC](https://argo-cd.readthedocs.io/en/release-3.5/operator-manual/rbac/), [`app sync`](https://argo-cd.readthedocs.io/en/release-3.5/user-guide/commands/argocd_app_sync/) and [`app rollback`](https://argo-cd.readthedocs.io/en/release-3.5/user-guide/commands/argocd_app_rollback/).
- Argo CD v3.5.5 source: [`ApplicationSyncRequest`](https://github.com/argoproj/argo-cd/blob/v3.5.5/server/application/application.proto#L126-L141), [server sync and rollback](https://github.com/argoproj/argo-cd/blob/v3.5.5/server/application/application.go#L2084-L2325) and the [controller's sync](https://github.com/argoproj/argo-cd/blob/v3.5.5/controller/sync.go).
