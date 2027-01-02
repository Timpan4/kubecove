# Helm releases and reconciliation

Open **Helm** to inspect releases, compare a stored manifest with live resources or review a release change. Reading **Reconciliation** makes no changes.

## Inspect a release

1. Open **Helm** for the workspace's primary context. To inspect a release in another context, follow the Helm owner from a resource there. Verify the context shown.
2. Use namespace filters and **Search releases...** to find the release.
3. Choose **Cards** or **List**, then select **Details**.
4. Review release namespace, status, revision, chart, and available metadata.
5. Select **Rendered YAML** when you need the manifest stored with the release.
6. Open **Reconciliation** and review every result category.
7. Select **View resources** to inspect matching live objects in the Resource browser.

The overview can summarize **Releases**, **Namespaces**, **Deployed**, **Pending**, and **Failed** states reported by Helm storage. A release status is not proof that every referenced live object matches its intended state.

## Understand reconciliation results

| Result | Meaning |
| --- | --- |
| **Tracked** | A manifest reference and matching live object were found. |
| **Unlabeled live** | The expected live object exists without the explicit release label used by the bounded label scan. |
| **Missing** | A decoded manifest reference has no matching live object in the available result. |
| **Label-only** | A live object has the explicit release label but was not found in the decoded manifest references. |
| **Unavailable** | KubeCove could not establish the comparison result from available evidence. |

KubeCove also performs a bounded scan for explicit `helm.sh/release=<release>` labels. That conservative scan is not proof that Helm owns every labeled object, and it is not a complete scan of every Custom Resource Definition in a cluster.

## Change a release

Check the context and namespace first. If the release names an Argo CD or Flux owner, follow the source link to make a lasting change. The controller can undo a direct change on its next reconciliation.

| Goal | Where to start | What to check |
| --- | --- | --- |
| Install | On **Helm**, choose **Install chart**. | Enter a new release name and namespace, then select the chart and supply values. |
| Upgrade | Open a release and choose **Upgrade**. | Check the chart version, dependencies and changes to supplied values. |
| Roll back | Choose **Roll back** and select a revision. | Check which earlier configuration the new revision will restore. If an upgrade looks stuck, first verify that no other Helm client is still working. |
| Remove | Choose **Uninstall**. | Read the deletion list, hooks and objects that will remain. |

For a chart, choose a local archive or use **Add chart source** to approve an HTTPS repository or OCI registry. Select a chart and version, then fetch it. Approval and source credentials last for this session. A remote server refuses private, loopback and link-local chart addresses. Use the local desktop app for an internal registry.

1. Choose the review button for the operation. Correct missing dependencies or invalid values before continuing. If the Helm rendering engine is missing, only uninstall is available.
2. Check the release revision, values, object changes, hooks, CRDs and cluster reads separately. An install can create missing CRDs from the chart's `crds` directory. Upgrades and uninstalls leave those CRDs in place.
3. Confirm once. If the release or an affected object changed, reload it and review again. Use **Show run** to inspect the result for each step, including the release record.
4. Check the workload in [Resource details](https://github.com/Timpan4/kubecove/wiki/Resource-Details). Kubernetes can accept all writes while a rollout still fails.

Stopping a run leaves earlier changes in place. A failure does not trigger an automatic rollback. An **Unconfirmed** write stops the run because its answer was lost. Inspect the release history and live objects before starting another operation.

## Resolve empty or incomplete results

- **No Helm releases**: confirm the context, namespace scope, Helm storage access, and that releases exist there.
- **No matching releases**: clear the search or choose another namespace.
- **No manifest resources decoded**: release storage did not yield usable manifest references.
- **Manifest list truncated by backend.**: comparison covers only the returned bounded list.
- **Loading reconciliation...**: wait before treating counts as final.
- **Helm reconciliation unavailable**: inspect the displayed API or access error and retry after correcting it.
- **No manifest or explicit Helm-labeled live resources were found.**: no evidence was found by either supported method; this is not a universal ownership verdict.

Related: [Resource browser](https://github.com/Timpan4/kubecove/wiki/Resource-Browser), [Guarded Operations](https://github.com/Timpan4/kubecove/wiki/Guarded-Operations), and [GitOps](https://github.com/Timpan4/kubecove/wiki/GitOps-Argo-CD-and-Flux).
