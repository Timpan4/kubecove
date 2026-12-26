# ADR 0039: Guarded Flux reconcile, suspend and resume

## Status

Proposed on 2026-12-23. Accepted by the owner on 2026-12-24.

The comparison of the source's artifact was accepted on 2026-12-25 under the owner's delegation for roadmap Waves 2 and 3.

This record adds the operations below to the read-only scope of [ADR 0015](0015-flux-inspection-roadmap.md). [ADR 0044](0044-flux-exceptional-recovery.md) asks separately for HelmRelease retry reset and forced releases, which are not accepted and not implemented.

## Context

KubeCove shows why a Flux delivery is stuck, but a user has to leave it for `flux` or `kubectl` to request a reconcile or lift a suspension. Those tools give no review of the target, its owner or what waits behind the suspension.

Flux has no operation API. A client asks for work by editing the object:

- A new value of the `reconcile.fluxcd.io/requestedAt` annotation queues a reconcile. The controller reports the last value it acted on in `status.lastHandledReconcileAt`. The [Kustomization](https://fluxcd.io/flux/components/kustomize/kustomizations/#triggering-a-reconcile), [HelmRelease](https://fluxcd.io/flux/components/helm/helmreleases/#triggering-a-reconcile), [GitRepository](https://fluxcd.io/flux/components/source/gitrepositories/#triggering-a-reconcile), [OCIRepository](https://fluxcd.io/flux/components/source/ocirepositories/#triggering-a-reconcile), [HelmRepository](https://fluxcd.io/flux/components/source/helmrepositories/#triggering-a-reconcile), [HelmChart](https://fluxcd.io/flux/components/source/helmcharts/#triggering-a-reconcile) and [Bucket](https://fluxcd.io/flux/components/source/buckets/#triggering-a-reconcile) pages document it.
- `spec.suspend: true` stops reconciling. `false` or no value resumes it. The same pages document it.

Two behaviors matter for safety and are visible only in the controllers' source, read at kustomize-controller v1.10.3, helm-controller v1.7.3 and the main branch of source-controller:

- A suspended object still gets `lastHandledReconcileAt` updated, although nothing was reconciled ([kustomize-controller](https://github.com/fluxcd/kustomize-controller/blob/v1.10.3/internal/controller/kustomization_controller.go), [helm-controller](https://github.com/fluxcd/helm-controller/blob/v1.7.3/internal/controller/helmrelease_controller.go)). A handled token therefore does not prove work.
- A handled token is also recorded when the controller stopped to wait for a dependency or a chart.

## Decision

### Operations and fields

| Operation | Merge patch, besides the preconditions |
| --- | --- |
| Reconcile | `metadata.annotations["reconcile.fluxcd.io/requestedAt"]`: a new token |
| Suspend | `spec.suspend: true` |
| Resume | `spec.suspend: false` and a new `requestedAt` token |

Resume writes the token so that its pickup can be told apart from an older reconcile. It writes `false`, as the Flux pages show for a live patch. No other field is written, and no request takes a field name, value or patch from the client.

Rust makes the token when it prepares the review: the UTC time in RFC 3339 with nanoseconds, the form the Flux CLI uses. Flux compares tokens only for equality.

KubeCove does not run or bundle the Flux CLI.

### Allowlist

| Kind | API version |
| --- | --- |
| Kustomization | `kustomize.toolkit.fluxcd.io/v1` |
| HelmRelease | `helm.toolkit.fluxcd.io/v2` |
| GitRepository, OCIRepository, HelmRepository, HelmChart, Bucket | `source.toolkit.fluxcd.io/v1` |

The kind and version must be in this list and be the version that API discovery returns for the cluster. An older served version stays inspectable and gets a reason instead of an action. A new version needs a check of the Flux documentation and an edit here.

An OCI HelmRepository holds only settings and is never reconciled, so it has no operations. Notification kinds have none here. Image kinds have none either, because reconciling image automation can write to Git. ADR 0044 covers that.

### Review and execution

The commands are `get_flux_operation_state`, `preview_flux_operation` and `execute_flux_operation`. Reviews use the shared store of [ADR 0024](0024-resource-actions-review.md) and [ADR 0037](0037-session-revocation-and-action-authorization.md) in their own instance: one pending review per session, five minutes, single use. Execution accepts only the review ID.

A preview:

1. Requires the UID of the object the user is looking at and refuses another one.
2. Binds the kubeconfig source and the resolved connection.
3. Checks `patch` on the exact resource and name with a SelfSubjectAccessReview.
4. Sends the exact patch as a server dry run, with the UID and resourceVersion as preconditions.
5. Stores the target, API resource, patch and normalized dry-run result in Rust.

For a reconcile or resume of a Kustomization or HelmRelease, the review also binds the artifact its source offers: the source's UID, the revision and the digest (amended on 2026-12-25).

Execution consumes the review first, then checks the source and connection, reads the object and compares its UID and resourceVersion. It checks the permission, repeats the dry run and compares the result, compares the source's artifact with the reviewed one, checks the permission again, confirms that the session and review are active, and sends one patch. Any difference ends with no write and needs a new review. A source whose artifact could not be read at review is listed as a gap and not compared. Flux updates the status of its objects often, so a review can go stale without a person's edit.

Clients for confirmed operations do not use kube-rs retries, which would send a patch again after a 503 or 504. This also applies to the other operations that use the bound client.

### What the review shows

The target and context, a sentence on the effect, each written field before and after, the declared dependencies and sources, what blocks the controller now, the owners of the object, HelmRelease remediation and drift settings, and the consumers of a source. Reads that fail or time out are listed as gaps and do not stop the review. A dry run validates the request only. It says nothing about what the controller will do.

### Suspended objects

A reconcile request on a suspended object does nothing and would still be recorded as handled, so KubeCove refuses it and says to resume first. While a Kustomization or HelmRelease is suspended, the review of Resume names the newer artifact that waits. Flux does not look for new revisions of a suspended source, so for a source the review says that this is unknown.

### Ownership

A parent Kustomization, HelmRelease or Argo CD Application can manage the Flux object. If its source sets `spec.suspend`, it writes that value back. Suspend and Resume name each claimed owner and say to change the source to keep the value. A Kustomization that manages itself, such as `flux-system`, cannot be resumed from Git while it is suspended. The review says so. Ownership comes from labels and annotations and does not block the operation.

### Result and observation

A write answered with success is **accepted**: the API server stored the request. It does not say that a controller saw it. A timeout, a dropped connection, a 408 or any 5xx is **unconfirmed**. KubeCove reports that, never sends it again, and returns the token so that a read can settle it. A suspend writes no token, so after a lost answer its result stays unknown even if the object is suspended.

What happened afterwards is reported only by `get_recovery_report`. The client takes a snapshot before execution and passes it with the token, action and submission time. These are separate claims:

- Acknowledged: `status.lastHandledReconcileAt` equals this token.
- Finished: the controller reports a result for the current generation after the request.
- Revision and workload: read from the applied revision and the live workloads.

A Ready condition from before the request never counts as a result. Another token in the annotation means a later request replaced this one.

## Consequences

- Kubernetes RBAC decides. A user with `patch` on the resource can already do this with `kubectl`, and also change any other field.
- KubeCove cannot tell the Flux controllers who asked. The API server audit log can.
- A reconcile of a Kustomization or HelmRelease uses the artifact its source already has. It does not fetch the source.
- MCP stays read-only and gets none of these commands.

## Failure modes to verify

- An unsupported kind or version, or a suspended object, gets a write.
- A replaced object, newer resourceVersion, other source or other connection is written after review.
- Permission is lost between review and write, or a changed dry-run result is ignored.
- A review is used twice, or an ambiguous write is sent again or shown as success.
- A handled token on a suspended object, or an old Ready condition, is shown as success.
- After a lost answer, a new review starts while the first request can still arrive.
