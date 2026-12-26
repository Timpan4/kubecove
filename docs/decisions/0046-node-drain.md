# ADR 0046: Node drain

## Status

Accepted on 2026-12-24 under the owner's delegation for roadmap Waves 2 and 3.

This record adds draining a Node under [ADR 0004](0004-guarded-cluster-operations.md). It uses the multi-object Plan of ADR 0045 and depends on it.

## Context

Taking a Node out of service needs two things: no new Pods on it, and its current Pods moved elsewhere. `kubectl drain` does both, but it reports what it finds while it runs, and an interrupted terminal leaves the user to work out what happened.

Kubernetes has no drain operation. A client cordons the Node by setting `spec.unschedulable`, then asks for each Pod to be evicted. The [Eviction API](https://kubernetes.io/docs/concepts/scheduling-eviction/api-eviction/) checks PodDisruptionBudgets and then deletes the Pod gracefully. A direct delete skips that check.

## Decision

### Steps

A drain is one Plan with separate items in this order:

1. Cordon the Node. An already cordoned Node gives an unchanged item that is not sent. The start then checks that the Node is still cordoned, and evicts nothing if it is not.
2. One eviction per Pod, ordered by namespace and name.

The Plan is not atomic. Each item has its own review and outcome. If the cordon fails or is unconfirmed, no Pod is evicted, whatever the failure policy says.

### Preview

Rust reads the Node, the Pods assigned to it and the PodDisruptionBudgets in all namespaces. The review binds the Node's UID and each Pod's UID. It names each Pod's controlling owner and sorts the Pods like this:

| Pod | Result |
| --- | --- |
| Static (mirror) Pod | Excluded. The kubelet runs it from the Node, so an eviction does not stop it. |
| Already terminating | Excluded |
| Finished (Succeeded or Failed) | Excluded. It runs nothing, and evicting it would remove its logs. |
| Controlled by a DaemonSet | Blocked. Excluded with `ignoreDaemonSets`. |
| No controller | Blocked. Ready with `evictUnmanaged`, with a notice that nothing creates it again. |
| Uses an `emptyDir` volume | Blocked. Ready with `deleteEmptyDirData`, with a notice that names the volumes. |
| A PodDisruptionBudget refuses it now | Blocked, with the budget and its healthy and required counts |
| Anything else | Ready, after the permission check and a server dry run of the eviction |

The budget check follows the API server:

- A Pending Pod is evicted without a budget check.
- A Pod that several budgets match cannot be evicted.
- A budget whose status is missing or older than its spec allows no eviction of a healthy Pod.
- For a running Pod that is not ready, [`unhealthyPodEvictionPolicy`](https://kubernetes.io/docs/tasks/run-application/configure-pdb/#unhealthy-pod-eviction-policy) decides. `AlwaysAllow` lets it go. `IfHealthyBudget`, the default, lets it go when enough other Pods are healthy. An unknown policy blocks it.

When a budget allows fewer evictions than the drain needs, the preview says that later ones wait.

The drain can be confirmed only when no item is Blocked, Denied or Unavailable. It also cannot be confirmed when the Pod list or the budget list is denied, fails or is longer than 2,000 objects, because a budget that KubeCove did not see could protect any Pod. A Plan with more than 500 items is refused.

### Eviction

Each eviction is a `policy/v1` Eviction with the reviewed UID as a precondition. It binds no resourceVersion, because a running Pod's status changes often. A new Pod with the same name is never evicted by an old review.

Before each eviction the engine repeats the permission check and the dry run, and checks that the session is still active. The answer decides what follows:

| Answer | Meaning |
| --- | --- |
| Success | Kubernetes accepted the eviction. The Plan then waits until the Pod with that UID is gone, before the next item. |
| 429 | A budget refuses it now. Nothing was written, so it is asked again until the Pod timeout. |
| 404, or another UID | The reviewed Pod is already gone. Nothing is evicted. |
| Another refusal | The item failed. Nothing was written. |
| Timeout, lost connection or 5xx | Unconfirmed. It is never sent again, and the Plan stops. |

`podTimeoutSeconds` limits how long one Pod may be refused by a budget or stay terminating. A Pod that was accepted for eviction and outlasts it is reported as accepted and still terminating, never as gone, and the Plan stops. The default is 300 seconds and the maximum 3,600.

An accepted eviction says that Kubernetes will stop the Pod. It does not say that a replacement runs elsewhere.

### Limits

- KubeCove never deletes a Pod directly in a drain, not even after a timeout or for a Pod without a budget. There is no fallback when the Eviction API is unavailable.
- `ignoreDaemonSets`, `evictUnmanaged`, `deleteEmptyDirData`, `gracePeriodSeconds` and `podTimeoutSeconds` are the only choices. There is no general force option and no way to ignore a budget.
- `gracePeriodSeconds` must be at least 1. Zero removes the Pod from the API without waiting for its containers, which is a force delete.
- Pods that arrive after the review are not evicted. A Pod can tolerate the cordon or be bound just before it. A new drain review shows them.
- KubeCove never removes finalizers and never deletes the Node.

### Stop and continue

With the default policy, the Plan stops after the first failed item. With `continue`, later Pods are still tried after a clear failure. An unconfirmed item always stops it.

A user can stop a running drain. The item in flight finishes and the remaining ones are reported as not started. Stopping does not undo an accepted eviction.

**The Node stays cordoned** after a completed, failed or stopped drain. KubeCove does not uncordon it, because only the user knows whether the Node should take new Pods again. Uncordon is a separate reviewed action.

To continue a stopped drain, the user reviews again. The new preview reads the cluster as it is then, so evicted Pods are not listed and the cordon is unchanged.

### Reconnect

The backend session owns the run. A client that loses its connection reads the run again by its ID and never starts or resends anything. The review is consumed when the run starts, so confirming it twice cannot evict twice.

If the backend process or the session ends, the run ends and is not resumed. The API server can still complete the evictions it accepted. The only way forward is a new review.

## Consequences

- The user needs `get` and `patch` on the Node, `list` on Pods and PodDisruptionBudgets in all namespaces and `create` on `pods/eviction`. Someone with access to a few namespaces cannot drain a Node in KubeCove.
- A budget that allows nothing at review time blocks the whole drain. `kubectl drain` would start and wait instead.
- Finished Pods stay on the Node, unlike with `kubectl drain`.
- The cordon binds the Node's resourceVersion. A kubelet status update between review and confirmation can make it stale, which needs a new review and evicts nothing.
- If `kubecove-server` runs on the drained Node, its own eviction ends the run. The Node stays cordoned and a new review shows what is left.
- MCP stays read-only and gets no drain command.

## Alternatives not chosen

- Start the drain when a budget allows nothing yet, and wait until the Pod timeout. The user would see the conflict only after the Node is cordoned.
- Evict finished Pods, as `kubectl drain` does. Their logs are often the reason to look at the Node.
- Allow a grace period of zero. It hides a force delete behind a number.

## Failure modes to verify

- A denied or truncated budget list still gives a drain that can be confirmed.
- A static, DaemonSet, unmanaged or `emptyDir` Pod is evicted without its option.
- A replaced Node or a new Pod with an old name is cordoned or evicted by an old review.
- An unconfirmed eviction, a second confirmation or a reconnect sends an eviction twice.
- A refused eviction turns into a delete.
- An accepted eviction is shown as a Pod that is gone or rescheduled.
- A stop, a failure or a lost session uncordons the Node or evicts further Pods.
- On a multi-node cluster: a Pod does not move, or a budget with one allowed eviction loses two Pods at once.
