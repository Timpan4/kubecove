# Resource details

Select a Resource browser row to open details for one exact Kubernetes object. Available tabs depend on kind, cluster APIs, and access.

## Read the Details tab

**Details** combines the object's current summary with the evidence KubeCove can read:

- status, readiness, restart, and owner badges;
- **Incident summary** and **Timeline** from available status and event signals;
- Kubernetes **Conditions**;
- labels, annotations, identity, and other **Metadata**;
- **Containers** and their observed states for supported workloads;
- **Advanced metadata** and structured status details.

KEDA ScaledObjects and cert-manager Certificates also get a profile section on top of this generic view. It shows their conditions, main fields and the objects they reference, each marked when it is missing, denied, replaced or not owned. A condition that its controller last reported for an older version of the object is marked **Earlier generation**. Trigger settings and Secret data are never read into it. An API version the profile does not cover keeps the generic view and says why.

Pods and their controllers show **Related objects** when a ScaledObject targets them or when they mount the Secret of a Certificate. Each kind is checked in the object's namespace, up to 500 objects.

**No active incident signals** means none were found for this object from available evidence. It is not a complete forensic conclusion. Missing events, conditions, or fields can mean the API did not return them or the current identity cannot read them.

**Storage diagnosis**, **Diagnosis** and **Rollout diagnosis** show a badge beside their heading when they lack evidence. It names what was not read, such as **Partial · Nodes denied**, or says **Partial** when several reads are missing. The section explains each gap.

## Find out why a Pod is Pending or a Job failed

**Diagnosis** appears in Details when the object shows one of these states. It only reads, and it opens the objects it names.

- **Pending Pod**: the scheduler's own message, the Pod's effective requests, its declared constraints and claims, and what each node has left.
- **Workload without its Pods**: the refusal its controller reported and the ResourceQuota it names, with current use.
- **Job**: the reason it failed, its attempts, and the exit code of each failed container that still exists, with **Logs**.
- **CronJob**: its last runs, matched to their Jobs by owner UID.

Requests, measured use and allocatable are different amounts, and each is labelled with its source. Node room does not predict where a Pod can go, because taints, affinity and volumes are not part of that sum. It counts Pods in every namespace, so it needs permission to list nodes and all Pods. **Not known** lists what could not be read, including Pods that were already deleted. The diagnosis shows when it was read. Select **Refresh** to read it again.

## Read the timeline

Timeline entries use compact, expandable cards with source labels on the card edge. Errors are red, warnings and restarts are yellow, and informational signals are blue. Select an entry to read its original message, condition and state or reported title, and timestamp. A separator divides messages from facts.

Entries run oldest first without same-time groups. The date heading is hidden when all dated entries are from today. Evidence without a timestamp appears separately under **Time not reported**.

Use **Expand all** or **Collapse all** for the current timeline. **Settings > General > Expand timeline by default** controls the initial state across resources and workspaces. It is off initially. Individual entries can still be opened or closed, and changing resources uses the saved default again.

## Choose the right tab

| Tab | Use it for |
| --- | --- |
| **Events** | Review Kubernetes events associated with the exact object. Events expire and may be unavailable. |
| **Logs** | Read supported Pod or container logs. Choose the exact container and relevant time range. |
| **Exec** | Open terminal sessions, one per tab, in an exact Pod and container. |
| **Forward** | Start a localhost port forward for a supported Pod or selector-backed Service. |
| **Revisions** | Inspect available Deployment revision history and related ReplicaSets. |
| **Argo CD** | Inspect Argo ownership or Application data when available. |
| **Actions** | Scale, pause, restart, roll back, edit containers and metadata, or delete. Every change is dry-run by the API server and reviewed before it applies. See [Guarded Operations](https://github.com/Timpan4/kubecove/wiki/Guarded-Operations). |
| **YAML** | Read rendered object YAML or enter the guarded edit-and-apply flow. |

Not every tab appears for every kind. For example, Exec and logs need an appropriate Pod/container target; revisions apply to supported workload history; guarded actions support only their documented kind matrix.

## Inspect YAML and Secrets safely

The YAML tab can switch between Kubernetes-style and apply-clean shapes, and between supported encodings. Apply-clean removes server-managed fields for a safer editing base; it is not a copy of the original manifest source.

Secret values remain redacted by default. Any available per-key reveal is transient and limited to the current view. Do not paste revealed values into issues, screenshots, chat, or diagnostics. Connected Argo Secret values remain masked before crossing the backend boundary.

## Follow ownership before changing live state

Use owner metadata, the ownership map, GitOps indicators, and Helm release information to identify a source of truth. A direct Kubernetes action changes the live object; it does not update a Git repository, Argo Application source, or Helm values. A controller can reconcile the direct change away.

For supported mutations, follow [Guarded Operations](https://github.com/Timpan4/kubecove/wiki/Guarded-Operations) or [Edit and apply YAML](https://github.com/Timpan4/kubecove/wiki/Edit-and-Apply-YAML).

## Resolve incomplete details

- **Loading details**: wait for the exact-object request to finish.
- **Failed to load details**: confirm the object still exists and the current identity can get it.
- **Status loaded; event signals are unavailable**: inspect status, then verify event access separately.
- **None detected** or **None**: no value was found in available data; this is not proof the cluster has no related evidence.
- **Loading Exec** or **Failed to load Exec**: verify Pod/container availability and exec permission, then select **Retry**.

For a broader symptom workflow, open [Troubleshooting](https://github.com/Timpan4/kubecove/wiki/Troubleshooting).
