# GitOps: Argo CD and Flux

Use the GitOps screen to inspect provider CRDs in the selected Kubernetes context. See the [KubeCove Wiki](https://github.com/Timpan4/kubecove/wiki) for related guides.

![Argo CD application health and source revisions with Flux resources in the GitOps sidebar](https://raw.githubusercontent.com/Timpan4/kubecove/main/docs/assets/wiki/gitops-overview.png)

## Detect providers and inventory

1. Open **GitOps** for the workspace and cluster context.
2. KubeCove discovers installed CRDs through the Kubernetes API.
3. Select a provider group to list its resources. Argo CD requires its Application CRD. Flux is detected when any supported Flux CRD is installed, and lists only installed kinds.

Argo CD inventory includes **Applications**, **ApplicationSets**, and **AppProjects**. Application rows expose sync and health status, source and destination details, and tracked-resource counts when the CRD supplies them. ApplicationSet and AppProject details are CRD-backed YAML, metadata, and status views.

Flux inventory is grouped into Sources, Workloads (Kustomizations and HelmReleases), Notifications, and Image Automation. Each installed kind can show readiness, suspension, source reference, interval, applied revision, status message, and inventory entries when its CRD reports them.

```mermaid
flowchart LR
  K[Kubernetes API discovery] --> D{Provider CRDs installed?}
  D -->|Argo CD| C[CRD inventory: Applications, ApplicationSets, AppProjects]
  D -->|Flux| F[CRD inventory and status]
  C --> T{Selected Argo transport}
  T -->|Kubernetes| S[CRD status and managed-resource list]
  T -->|Connected HTTPS| A[Argo API: managed resources, comparison, actions]
  A --> P[Review and confirm a supported operation]
  S --> P
  F --> P
```

## Compare deliveries

Open **All deliveries** from GitOps to compare Argo CD Applications, Flux Kustomizations and HelmReleases across the workspace. Check the coverage for each context. A failed refresh can leave rows from an earlier read. Group by context or owner to separate same-named objects.

Open a row to inspect its **Delivery** evidence. A sync window can hold a change, a failed dependency can block it, and an applied revision can still leave a failing workload. If ownership or running images cannot be verified, follow the missing read before drawing a conclusion. Check the row's context again before starting an operation.

## Inspect Argo CD Applications

Open an Application to review its delivery status, history, conditions, operation state, and managed resources. Select a managed resource for its identity, health, sync status, pruning requirement, and available server action list.

Choose one transport for each Argo Application view:

- **Kubernetes** reads the Argo Application CRD and its reported status through the selected cluster context. It can show status resources and history, but cannot claim an exact desired state or diff.
- **Connected Argo CD** uses the configured Argo CD HTTPS API for that workspace and cluster context. It returns Argo-managed resources and authoritative target, live, normalized-live, and predicted-live state for a resource comparison.

When an Application's manifests are too large to load together, such as Argo CD managing its own CRDs, connected inspection lists resources from the Application status and loads each resource's comparison when you select it.

Connected inspection can visibly fall back to one complete Kubernetes inspection when a required connected read fails. KubeCove preserves the sanitized connected failure, identifies Kubernetes provenance, and never mixes the two transports. Operations stay bound to the transport reviewed at preflight and do not switch after confirmation.

## Run Argo CD operations

Operations are typed, allowlisted, scoped to one Application, and reviewed by preflight before they run.

| Transport | Available screen operations |
| --- | --- |
| Connected Argo CD | Refresh, hard refresh, sync with optional revision, prune, dry-run, or replace settings, retry of the recorded sync, rollback to the previous or a selected history entry, termination of the running operation, and the resource actions Argo CD reports |
| Kubernetes | Refresh, hard refresh, sync with the same reviewed settings, and retry of the recorded sync |

Use this sequence:

1. Review the Application, transport, target revision, selected resources, and sync options.
2. Start refresh or sync. KubeCove preflights the exact request before submitting it.
3. For sync choices beyond the Application defaults, type the exact Application name to enable confirmation. An Application with several sources syncs each source at its own revision, so it takes no revision override.
4. Check the sync options in the review. They include the Application's own options and the ones you added. **Replace** adds `Replace=true`, so Argo CD replaces resources instead of applying changes to them. Argo CD deletes and recreates a resource whose own sync options include `Force=true`, and the review warns about this. KubeCove never turns on force itself.
5. Run the reviewed request immediately. The preflight session is single-use, expires after five minutes, and binds the run to the exact request reviewed at preflight. A Connected review is kept in native secure storage and can survive an app restart during that lifetime. A Kubernetes-authorized review is bound to the reviewed kubeconfig source and connection and ends with the app. Before execution, KubeCove revalidates scope, Application identity, credentials, authorization, and the selected transport.
6. The Application list shows Argo CD's reported operation phase and the local request status for operations submitted through KubeCove. Application details show the reported operation phase and per-resource phases and messages when Argo CD provides them, including operations initiated outside KubeCove. Tracking of submitted requests continues while navigating within the same workspace and context. Acceptance is not proof that reconciliation has completed.

### Retry a recorded sync

**Retry recorded sync** runs the last sync Argo CD recorded again, with the same revisions, prune, dry-run and force settings, sync options and resources. The review lists them, and it says when the retry skips hooks. Choices under **Sync options** do not apply.

KubeCove refuses the retry and gives the reason when:

- an operation is still in progress;
- the Application's source changed since that sync;
- the record holds a setting KubeCove cannot replay;
- the sync was forced and not a dry run, because force can delete and recreate resources;
- you use a connected profile, automated sync is on and the record used another revision than the one the Application follows.

Review a new sync instead when the source or revision changed.

### Terminate a running operation

**Terminate operation** appears while an operation runs and needs a connected profile. The review shows when the operation started and who started it. If another operation replaces it before you confirm, KubeCove sends nothing. Resources that Argo CD already applied may remain in the cluster.

### Run a resource action

With a connected profile, select a managed resource to see the actions Argo CD reports for it, such as restart or scale. Fill in the parameters, then review and confirm the action. KubeCove refuses actions that Argo CD does not report or reports as disabled. An action changes the live resource directly. A later sync can overwrite it, so change the Application's source to keep it.

### Check the result

After a sync, retry, rollback, termination or resource action, **Recovery** shows five separate steps: request accepted, picked up by the controller, operation finished, revision applied and workload recovered. A finished operation does not prove that the workload recovered. **Check again** reads the state once more and changes nothing. The result names its operation, and it disappears when a newer operation starts or the Application is replaced.

If KubeCove loses the answer to a submission, it marks the operation **Unconfirmed** and does not submit it again. You can start a new review once Argo CD confirms the operation, or once a read at least 15 seconds after the answer was lost shows that nothing still runs that could be it. An operation with the same settings can be someone else's, so KubeCove says that it cannot tell whether it is yours.

### Refresh and permissions

Use the status menu beside the GitOps heading to check live-watch state and reload errors. **Refresh (clear cache)** clears cached data for this view and reloads active reads while preserving filters and selection. This refreshes KubeCove's view; **Refresh** and **Hard refresh** in the operation table request Argo CD to refresh the Application.

Connected operations require an active profile. Kubernetes operations require the Application namespace, current `resourceVersion`, and Kubernetes permission to patch the Application CRD. That check does not evaluate Argo CD RBAC. Exact target/live comparison requires a connected Argo CD profile.

## Connect Argo CD safely

Connected access is opt-in and set up per workspace. Open **Argo CD connection** beside the GitOps heading, or **Connect Argo CD** next to the transport picker in Application details. Connections saved there belong to that workspace, cluster context, and kubeconfig source. Other workspaces keep their own.

1. KubeCove looks for the Argo CD server Service in the namespaces you can read and preselects the most likely one. It reads `argocd-cmd-params-cm` to choose HTTP or HTTPS and the root path. **Advanced** lets you override the protocol, root path, and TLS server name. Use **External URL** for a server reached through ingress.
2. Enter a token or local login. Turn on **Remember credential in native keyring** to reconnect automatically whenever the workspace opens.
3. For a cluster Service, confirm the namespace, Service, Pod, and, for HTTPS, the certificate fingerprint shown before KubeCove sends the credential.

A healthy matching profile is selected automatically unless you explicitly choose another in Application details. A discovered Service with an unavailable reason cannot be tunneled; use an external URL or fix its stated prerequisite.

- Tokens, passwords, TLS configuration, and custom CA material stay in the Rust backend. The frontend receives typed summaries, not credentials.
- Without **Remember credential**, the token is memory-only. With it, KubeCove uses the native keyring; it has no plaintext credential fallback.
- HTTPS through a cluster Service accepts only the certificate you confirmed. With a remembered credential, its fingerprint is stored in the keyring. If Argo CD replaces its certificate, reconnecting fails and **Confirm target again** shows the new one.
- An external server URL must use HTTPS and cannot embed credentials. Insecure TLS and custom CA PEM apply only to external URLs and are session-only. Re-enter either setting after disconnecting or restarting.
- Connected profiles are bound to the selected cluster context and workspace. A profile outside that scope cannot be used.
- Argo Secret `data` and `stringData` are redacted before they cross the desktop boundary, regardless of viewing preferences. The persisted redaction default is redact; any per-key reveal is transient.

## Inspect Flux

KubeCove reads Flux through the Kubernetes API. Use its installed CRDs to inspect resources, YAML, metadata, status, source references, revisions, and inventory.

For image automation, follow the selected tag through the Git commit, source artifact and running Pods. A selected tag alone does not establish that it reached the workload. For notifications, check the Alert's sources and Provider. Their configuration cannot confirm delivery.

While a resource is suspended, Flux does not update its conditions. KubeCove then shows its health as Unknown and keeps the last report and revision as evidence.

Git-writing actions, CLI integration, and a connected Flux API transport are not available. Flux CRD status is not an exact desired-versus-live comparison.

## Run reviewed Flux operations

Open a Kustomization, a HelmRelease, or a Git, OCI, Helm, or Bucket source and select **Actions**. You can reconcile, suspend, or resume it. An operation that is blocked says why, for example a suspended object or a missing permission. Image automation kinds have no reconcile, suspend or resume buttons here. For edits, see [Change a definition](#change-a-definition).

1. Select an operation. KubeCove checks the exact object, your permission, and the change with the API server before it shows the review. Nothing is written yet.
2. Check the target, the effect, the changed fields, and the source and revision Flux will use. The review also shows dependencies, queued changes, drift correction, Helm remediation, and what may overwrite the change.
3. Submit the review once. If the object or your permission changed in the meantime, nothing is written and you need a new review.

**Request accepted** means that Kubernetes stored the request. It does not mean that Flux reconciled. The recovery view below it reports what Flux and the workloads did afterwards.

**Request unconfirmed** means that the answer was lost. The request may or may not be stored. KubeCove never sends it again and only observes the object. You can start a new review once a later read finds the request, or once a read at least 15 seconds after the answer was lost shows that nothing still runs that could be it.

A Kustomization or HelmRelease reconcile uses the artifact its source already fetched. If you expect a newer revision, open the source from the review and reconcile it first.

## Change a definition

Use **GitOps → Definitions** to work on desired state. A reconcile or sync asks a controller to act on an existing definition. Saving a definition can change what that controller deploys.

1. Start a draft from a template or open an existing definition. Keep one provider per draft. Argo CD supports Applications, ApplicationSets and AppProjects. Flux supports sources, Kustomizations, HelmReleases, image automation and notifications. Reference existing Secrets by name.
2. Edit the fields or YAML and preview again. Inspect the affected Applications, consumers, dependencies and removals. Check which differences KubeCove could establish. Missing inputs or an unknown target set limit what can be reviewed.
3. For an Application generated by an ApplicationSet, follow the parent. For a definition managed from Git, export the draft and submit it through the owning repository. Check exported text for sensitive values. KubeCove does not commit it for you.
4. When a direct change is available, review the [Plan](https://github.com/Timpan4/kubecove/wiki/Guarded-Operations#review-a-plan). For retirement, check what stays, which children may be deleted or pruned and who still uses the source. If the affected set changes, preview again.
5. After confirmation, check each result. A stored definition can still fail to reconcile. Follow the controller's revision and workload status separately.

## Investigate shared failures and administration

Open **GitOps → Administration** when several applications fail together. Expand a source or controller failure to see the consumers you can read. A missing consumer may be outside your access. The administration inventory requires additional permissions.

- **Argo CD** shows repositories, destinations, projects and sign-in configuration. Before changing or removing a registration, check the Applications and generators that depend on it. For registration or credential rotation, name the existing credential Secret. Check the target in the Plan before confirming. Change a controller-managed registration at its source.
- **Flux** shows tenant boundaries, the identities controllers use and available Flux Operator resources. Review the upgrade guidance and export available changes for the owning repository. Preparing an upgrade here does not install it.

## How KubeCove judges recovery

KubeCove records the controller and its workloads before a reviewed operation, then compares live objects with that snapshot. Five stages are judged separately, because each is a different claim.

| Stage | What confirms it |
| --- | --- |
| Accepted | Argo CD or Kubernetes answered that it accepted the request. If that answer was lost, the Application or Flux object has to show the request. |
| Acknowledged | Argo CD reports an operation with a new start time, or Flux reports that it handled this request's token. A suspend or resume is matched by the observed generation. |
| Finished | The Argo CD operation succeeded, or the Flux object is Ready for its current generation. |
| Revision | The controller reports the reviewed revision applied. With several sources, each is compared in its own position. |
| Workload | The rollout is complete and every Pod of the current template is ready. |

- A Ready or Healthy status from before the operation is not a result of it. While the controller is offline, the operation stays in progress.
- If a later request replaces yours, KubeCove reports it as superseded, because the result of yours can no longer be observed.
- Argo CD gives an operation no ID, so KubeCove compares its settings with the reviewed ones. If the answer to a sync was lost, someone else's identical sync looks the same. KubeCove then says that it cannot tell them apart.
- A Flux reconcile or resume carries its own token, so KubeCove recognizes it even if the answer was lost. A suspend has none. If its answer was lost, someone else can have suspended the object, so the result stays unknown.
- A finished operation is not a recovered workload. If the new Pods crash, the report says that the workload did not recover. KubeCove keeps checking for up to 30 minutes, because a crashing Pod starts again within minutes. It stops at once if the Argo CD operation itself failed. Flux tries again on its own, so KubeCove reads on after a failed Flux object.
- If the workload already ran and did not change, the report says so. The operation is then completed, not recovered.
- A workload that KubeCove did not read before the operation counts only if it was created after the operation was sent. Otherwise the result is unknown, because it can have run all along.
- If a workload was scaled to zero before, its new Pods count only if the cluster records Argo CD or Flux as the one that set the replicas. If an autoscaler, `kubectl` or someone unknown did, the operation is completed, not recovered.
- A Pod that finished its work does not have to be ready.
- A workload that a selective sync left out, or that Argo CD still reports OutOfSync, leaves the result unknown even if it changed.
- A resource action counts only if the Pods were replaced, the images changed or it brought back a workload from zero, because an autoscaler can change the replicas at any time. If its answer was lost, the result stays unknown, because someone else can have made the change.
- A termination, a suspend and a dry run can complete, but they never count as a recovery. Resources that a terminated sync already applied can remain.
- A replaced object, a destination in another cluster, and a denied or truncated read leave the result unknown, with the reason.

These reads change nothing and never repeat an operation.

## Resolve common failures

| Symptom | What to check |
| --- | --- |
| Argo CD or Flux is unavailable | Select the intended cluster context and confirm the provider CRDs are installed and readable. Argo detection requires the `argoproj.io` Application CRD. |
| No Argo CD server is found | Core (headless) Argo CD installs have no `argocd-server` Service or API, so connected access is unavailable; use the Kubernetes transport. Otherwise, discovery needs read access to Services, either cluster-wide or in the namespaces that hold Argo CD Applications. Discovery errors appear in the connection dialog. For a server reached through ingress, use **External URL**. |
| A discovered Argo server is unavailable | Read its stated Service prerequisite. Private tunneling requires a selector-backed Service, TCP port, and ready target Pod; otherwise use a reachable manual HTTPS URL. |
| The certificate changed since it was confirmed | Argo CD now serves a different certificate. Select **Confirm target again**, check the new fingerprint, and connect. |
| Connected inspection or an operation is unavailable | Connect a profile for the current workspace and cluster context. Recheck the URL, credentials, TLS settings, and server response. |
| Kubernetes operation is unavailable or unauthorized | Confirm Kubernetes RBAC allows patching the target Application, and that its namespace and current `resourceVersion` are present. This is separate from Argo CD RBAC. |
| Connected operation is denied | Check the authenticated Argo CD user's authorization for that Application and action, then preflight again. |
| Preflight expired or changed | Start the action again and review the newly resolved request. Do not reuse the previous token. |
| The review was already submitted | The first submission's result is not known here. Check the Application before you start a new review. |

## Sources

See [reviewed Flux operations](https://github.com/Timpan4/kubecove/blob/main/docs/decisions/0039-guarded-flux-operations.md), [definition changes](https://github.com/Timpan4/kubecove/blob/main/docs/decisions/0051-gitops-definition-changes.md) and [GitOps administration](https://github.com/Timpan4/kubecove/blob/main/docs/decisions/0054-gitops-administration.md) for review and permission rules.

Safety and transport behavior is defined by [ADR 0002](https://github.com/Timpan4/kubecove/blob/main/docs/decisions/0002-argocd-native-kubernetes-api-first.md), [ADR 0007](https://github.com/Timpan4/kubecove/blob/main/docs/decisions/0007-gitops-providers-kubernetes-api-first.md), [ADR 0013](https://github.com/Timpan4/kubecove/blob/main/docs/decisions/0013-argocd-connected-inspection-and-operations.md), [ADR 0014](https://github.com/Timpan4/kubecove/blob/main/docs/decisions/0014-runtime-secret-disclosure.md), [ADR 0017](https://github.com/Timpan4/kubecove/blob/main/docs/decisions/0017-private-argocd-service-tunnels.md), and [ADR 0015](https://github.com/Timpan4/kubecove/blob/main/docs/decisions/0015-flux-inspection-roadmap.md).
