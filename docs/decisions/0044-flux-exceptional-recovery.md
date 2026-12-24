# ADR 0044: Flux retry reset, forced releases and image automation

## Status

Proposed on 2026-12-23.

An owner decides each of these on its own:

1. HelmRelease retry reset.
2. HelmRelease forced install or upgrade.
3. Whether image automation stays unavailable. This record proposes that it does.

They can be accepted or refused independently of each other and of [ADR 0039](0039-guarded-flux-operations.md). Neither is implemented.

## Context

A HelmRelease that failed as often as its remediation allows stops trying. Flux documents two requests for that case. Both are annotations that must carry the same new token as `reconcile.fluxcd.io/requestedAt`:

| Request | Annotation | Reported in | Documented effect |
| --- | --- | --- | --- |
| [Reset retries](https://fluxcd.io/flux/components/helm/helmreleases/#resetting-remediation-retries) | `reconcile.fluxcd.io/resetAt` | `status.lastHandledResetAt` and `status.lastHandledReconcileAt` | Clears the failure counts, so Flux continues under the install or upgrade remediation settings |
| [Force a release](https://fluxcd.io/flux/components/helm/helmreleases/#forcing-a-release) | `reconcile.fluxcd.io/forceAt` | `status.lastHandledForceAt` and `status.lastHandledReconcileAt` | Runs one Helm install or upgrade without a change to the spec |

They are easy to confuse and differ in risk. A reset only lets Flux try what it would have tried anyway. A force creates a new Helm revision even for a release that is in sync, runs the chart's hooks and can restart workloads.

The helm-controller source at v1.7.3 adds details that the documentation leaves out:

- Both requests are used [only once and only when the two tokens match](https://github.com/fluxcd/helm-controller/blob/v1.7.3/api/v2/annotations.go). The handled fields are updated even when the request was not used.
- `requestedAt` is recorded as handled when the controller stops to wait for a dependency or a chart. The reset or force is then lost, because its token no longer counts as new.
- [A changed generation also clears the failure counts](https://github.com/fluxcd/helm-controller/blob/v1.7.3/internal/action/reset.go). Resuming a suspended HelmRelease therefore has the effect of a reset.
- A force [does not upgrade a release whose Helm storage is locked](https://github.com/fluxcd/helm-controller/blob/v1.7.3/internal/reconcile/atomic_release.go). The controller unlocks it first.

## Decision

### Two separate operations

`resetRetries` and `forceUpgrade` are their own operation kinds, for `HelmRelease` at `helm.toolkit.fluxcd.io/v2` only. Each has its own review, effect sentence and patch. No review covers both, and Reconcile never adds either annotation.

| Operation | Merge patch, besides the preconditions |
| --- | --- |
| Reset retries | `requestedAt` and `resetAt`, with one token |
| Force upgrade | `requestedAt` and `forceAt`, with one token |

Everything else follows ADR 0039's rules for review, permission, dry run, execution and ambiguous results. This record repeats that contract as its own requirement, so refusing ADR 0039 does not remove it.

### What the review adds

- The install and upgrade strategy, retries, remediation and drift detection mode that Flux will follow, and the failure counts it reports.
- For a reset with no counted failure: that it only asks for a reconcile.
- For a force: that it creates a new release revision, runs hooks and can restart workloads, also when nothing changed.
- For both: that Flux drops the request if a dependency or the chart is not ready at its next attempt.

A suspended HelmRelease gets neither operation.

### Evidence

`lastHandledResetAt` or `lastHandledForceAt` with this token means the controller read the request. It does not prove a Helm action. A forced release is shown by a new entry in `status.history`, and the running revision by the live workloads. The shared recovery report makes these claims.

### Image automation

Reconciling or resuming an ImageUpdateAutomation can [commit and push to the branch in `spec.git.push`](https://fluxcd.io/flux/components/image/imageupdateautomations/#push). That is a write to Git with the controller's credentials, not a change in the cluster that Kubernetes RBAC describes. No KubeCove decision permits it.

All image kinds stay without operations. KubeCove refuses them in Rust with that reason. An ADR that accepts a Git boundary has to come first. It must cover showing the target repository and branch, separate authorization, and proof of the pushed commit and of the delivery that follows.

## Recommendation

Accept the reset. Accept the force with its stronger warning. Keep image automation unavailable.

## Failure modes to verify

- A reset writes `forceAt`, a force writes `resetAt`, or the tokens differ.
- Either operation is offered for another kind, another version or a suspended release.
- A handled token is shown as a completed release.
- An image kind gets a write through any operation.
