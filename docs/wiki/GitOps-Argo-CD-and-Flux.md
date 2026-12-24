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
  A --> P[Preflight, exact reviewed request, run]
```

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
| Connected Argo CD | Refresh, hard refresh, sync with optional revision, prune, dry-run, or force settings, and rollback to the previous or a selected history entry |
| Kubernetes | Refresh, hard refresh, and sync with the same reviewed settings |

Use this sequence:

1. Review the Application, transport, target revision, selected resources, and sync options.
2. Start refresh or sync. KubeCove preflights the exact request before submitting it.
3. For sync choices beyond the Application defaults, type the exact Application name to enable confirmation.
4. Run the reviewed request immediately. The preflight session is single-use, expires after five minutes, and binds the run to the exact request reviewed at preflight. Its native secure-storage record can survive an app restart during that lifetime; before execution, KubeCove revalidates scope, Application identity, credentials, authorization, and the selected transport.
5. The Application list shows Argo CD's reported operation phase and the local request status for operations submitted through KubeCove. Application details show the reported operation phase and per-resource phases and messages when Argo CD provides them, including operations initiated outside KubeCove. Tracking of submitted requests continues while navigating within the same workspace and context. Acceptance is not proof that reconciliation has completed.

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

Flux is Kubernetes-API-first and inspection-only in this release. Use its installed CRDs to inspect resources, YAML, metadata, status, source references, revisions, and inventory.

While a resource is suspended, Flux does not update its conditions. KubeCove then shows its health as Unknown and keeps the last report and revision as evidence.

Flux reconcile, suspend, resume, Git-writing actions, CLI integration, a connected Flux API transport, and mutation workflows are not available. Flux CRD status is not an exact desired-versus-live comparison.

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
| Preflight expired, was already used, or changed | Start the action again and review the newly resolved request. Do not reuse the previous token. |

## Sources

Safety and transport behavior is defined by [ADR 0002](https://github.com/Timpan4/kubecove/blob/main/docs/decisions/0002-argocd-native-kubernetes-api-first.md), [ADR 0007](https://github.com/Timpan4/kubecove/blob/main/docs/decisions/0007-gitops-providers-kubernetes-api-first.md), [ADR 0013](https://github.com/Timpan4/kubecove/blob/main/docs/decisions/0013-argocd-connected-inspection-and-operations.md), [ADR 0014](https://github.com/Timpan4/kubecove/blob/main/docs/decisions/0014-runtime-secret-disclosure.md), [ADR 0017](https://github.com/Timpan4/kubecove/blob/main/docs/decisions/0017-private-argocd-service-tunnels.md), and [ADR 0015](https://github.com/Timpan4/kubecove/blob/main/docs/decisions/0015-flux-inspection-roadmap.md).
