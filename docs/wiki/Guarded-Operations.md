# Guarded Operations

For one object, use **Actions**. For several objects, [review a Plan](#review-a-plan). To move workloads off a Node, [review a drain](#drain-a-node).

## Change one resource

Open the resource in Resource Details, then open **Actions**. The tab lists each action as a row, and **Filter actions** narrows the list.

Related: [Resource Details](https://github.com/Timpan4/kubecove/wiki/Resource-Details) · [GitOps](https://github.com/Timpan4/kubecove/wiki/GitOps-Argo-CD-and-Flux) · [Helm](https://github.com/Timpan4/kubecove/wiki/Helm-Reconciliation) · [RBAC](https://github.com/Timpan4/kubecove/wiki/RBAC-and-Permissions)

### Prerequisites for the actions below

- Select one built-in, namespaced resource in a workspace context. For GitOps custom resources, use the separate [GitOps reviews](https://github.com/Timpan4/kubecove/wiki/GitOps-Argo-CD-and-Flux). Secrets have no resource actions.
- Use an identity authorized for the action and able to create Kubernetes `SelfSubjectAccessReview` requests. The dry run requires the same permission as the live action.
- Confirm the exact target before changing it. The rows below act on the selected object.

| Action | Row | Supported kinds |
| --- | --- | --- |
| Scale | **Replicas** | Deployment, StatefulSet |
| Pause or resume a rollout | **Rollout** | Deployment |
| Rollout restart | **Restart** | Deployment, StatefulSet, DaemonSet |
| Roll back to an earlier revision | **Revision** | Deployment |
| Edit container image, environment, requests and limits | **Image**, **Environment**, **Requests and limits** | Deployment, StatefulSet, DaemonSet |
| Edit labels and annotations | **Labels**, **Annotations** | Deployment, StatefulSet, DaemonSet, Pod, ConfigMap |
| Delete | **Delete resource** | Deployment, StatefulSet, DaemonSet, Pod, ConfigMap |

A row you are not permitted to use stays visible and locked, and shows the Kubernetes verb and resource it needs. If a permission check fails or is inconclusive, the row stays locked.

## Guard sequence

```mermaid
flowchart TD
    A[Select exact resource] --> B[Edit rows or choose an action]
    B --> C[API server dry-run]
    C --> D{Dry-run succeeds?}
    D -- No --> E[Read error, fix access or input, check again]
    D -- Yes --> F[Review the API server result]
    F --> G[Apply or Delete]
    G --> I{Repeated dry run passes, permission confirmed and review current?}
    I -- No --> E
    I -- Yes --> H[Write and check refreshed resource state]
```

1. Every action starts with a dry-run against the API server. A dry-run changes nothing in the cluster.
2. The review dialog shows **API server result**, a diff between the current object and the object the server would store.
3. **Apply** or **Delete** checks the UID and resourceVersion and repeats the dry run. KubeCove then asks Kubernetes to confirm the exact write permission for that object. If the answer is missing, inconclusive or denied, KubeCove stops.
4. You have five minutes from the start of preview, including the final checks. If time runs out or a check fails, preview again. Each confirmation works only once in the session that created it.
5. After a successful action, details, YAML, revisions and resource lists refresh. Inspect the refreshed state before follow-up work.

Changing the selected resource or the kubeconfig source discards pending edits and reviews.

## Edit a workload

Replicas, container fields, labels and annotations are edits. You can change several rows and review them together.

1. Select **Edit** on a row and change the value. Edited rows show **Pending**, and **Revert** restores one row.
2. Repeat for other rows. The bar at the bottom counts pending changes, and **Discard** clears them all.
3. Select **Check changes**.
4. Read the diff in the review dialog, then select **Apply** or **Cancel**.

![Review of a payments-api Deployment change from two replicas to four before applying it](https://raw.githubusercontent.com/Timpan4/kubecove/main/docs/assets/wiki/guarded-operation-review.png)

Notes on individual rows:

- **Replicas** accepts zero or a positive integer and patches `spec.replicas`.
- **Environment** changes literal values. A variable that reads from a Secret or ConfigMap keeps its reference unless you replace or remove it.
- **Labels** and **Annotations** change the selected object's metadata. They do not change its Pod template or selector.

## Restart, pause, resume and roll back

These actions run on their own and keep any pending edits.

- **Restart** patches the Pod template annotation `kubecove.io/restartedAt`. It does not delete the workload.
- **Pause** and **Resume** on the **Rollout** row stop and continue a Deployment rollout.
- On the **Revision** row, choose a revision and select **Review rollback**. Rollback restores the complete Pod template of that revision, not only its image.

Each one opens the same review dialog before it applies.

## Delete one resource

1. Select **Delete** on the **Delete resource** row.
2. Check the resource kind, name, context, namespace, owner and consequences in the review. No typing is required.
3. Select **Delete** followed by the resource kind to confirm, or **Cancel**.
4. Verify the resource state after the refresh. The result reports the delete request. It does not prove that the resource has disappeared.

Delete targets one resource. The review names that resource. It does not analyze dependent resources.

## Skip change review

**Settings** → **Advanced** → **Skip change review** is off by default and warns before you enable it. When it is on, KubeCove skips the diff for successful single-resource Actions previews in every context. The time limit, dry runs and final permission check still apply. A failed dry run still opens the error, and delete always opens its confirmation dialog.

## Failure and recovery

- **Dry-run fails:** nothing is applied. Read the Kubernetes error, correct the input, target or access, then check again.
- **Resource changed since review:** the apply is rejected. Check the changes again against the current object.
- **Forbidden or unauthorized:** request the least-privilege RBAC that the locked row names, in the target namespace. Do not retry until access is corrected.
- **Request error after submission:** the final cluster state may be unknown. Read the resource state before retrying.
- **Delete result:** confirm that the resource is gone before recreating it or taking a dependent action.

## Review a Plan

A Plan lists the exact objects and changes in one context. You can start one from selected resource rows, a [manifest project](https://github.com/Timpan4/kubecove/wiki/Edit-and-Apply-YAML#preview-a-manifest-project), a Node drain or a [GitOps change](https://github.com/Timpan4/kubecove/wiki/GitOps-Argo-CD-and-Flux#change-a-definition).

1. For a bulk action, select rows in the resource table. The header selects the current page. Check the selected count, including rows hidden by a filter. Choose an action that all selected objects support, such as **Restart**.
2. Review the context, object names, differences and any exclusions. Check how many objects the confirmation will actually change. A blocked Plan cannot start.
3. Where **If an object fails** is available, choose whether to continue after a failure. Confirm once. The backend checks each target again before writing it.
4. Use **Show run** to follow the results. **Applied** means Kubernetes accepted the write. Check the workload separately. **Stop** prevents later work and leaves earlier changes in place.
5. If an answer is **Unconfirmed**, the run stops. Reopen the run in the same session and check live state before reviewing remaining work. KubeCove does not resend a write whose result is unknown.

## Drain a Node

1. Open a Node from **Cluster Overview**, then choose **Actions → Drain**. Check the context and Node name.
2. Select **Review drain**. Inspect the cordon, each Pod and its disruption budget. DaemonSet Pods can stay in place. Evicting a Pod with `emptyDir` loses that data. A Pod without a controller may never return. Allow each exception only after checking the affected Pods, then review again.
3. Check the grace period and wait per Pod. Confirm the cordon and eviction count. KubeCove cordons the Node first, then requests evictions one at a time. A PodDisruptionBudget can delay or block an eviction.
4. After a stop or failure, check which Pods left and whether replacements became ready elsewhere. A successful cordon remains in effect even after the run ends. Return the Node to scheduling separately when maintenance is complete.

## GitOps and Helm caution

In **Details**, **Ownership** can show Argo CD, Flux or Helm ownership. When it does, make desired-state changes in the source repository or release workflow. A guarded operation changes the live Kubernetes object only. It does not update a GitOps source or Helm release values, and reconciliation can replace a direct change.

For managed resources, treat scale, restart and edits as temporary operational changes unless the owning workflow records them. Avoid deleting a managed resource until you understand what its controller will do.
