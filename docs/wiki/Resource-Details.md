# Resource details

Select a Resource browser row to open details for one exact Kubernetes object. Available tabs depend on kind, cluster APIs, and access.

## Read the Details tab

**Details** combines the object's current summary with the evidence KubeCove can read:

- status, readiness, restart, and owner badges;
- **Incident summary** and **Timeline** from available status and event signals;
- Kubernetes **Conditions**;
- labels, annotations, identity, and other **Metadata**;
- **Containers** and their observed states for supported workloads
- [Delivery](https://github.com/Timpan4/kubecove/wiki/GitOps-Argo-CD-and-Flux#compare-deliveries) evidence linking running images to the applied revision and any hold or failure
- **Advanced metadata** and structured status details.

KEDA ScaledObjects and cert-manager Certificates also get a profile section on top of this generic view. It shows their conditions, main fields and the objects they reference, each marked when it is missing, denied, replaced or not owned. A condition that its controller last reported for an older version of the object is marked **Earlier generation**. Trigger settings and Secret data are never read into it. An API version the profile does not cover keeps the generic view and says why.

Pods and their controllers show **Related objects** when a ScaledObject targets them or when they mount the Secret of a Certificate. Pods that read that Secret into their environment count too. The row shows the main condition of the object, and its reason when it has a problem. Each kind is checked in the object's namespace, up to 500 objects.

**Settings → General → Resource profiles** has a switch for each profile. While one is off, KubeCove reads nothing for it and shows the generic view. **Check** asks the open context which versions it serves and whether you may do each read the profile needs. It reads no objects, and it also works while the profile is off. If the CRD is removed while an object is open, the generic view stays and the section says why.

**No active incident signals** means none were found for this object from available evidence. It is not a complete forensic conclusion. Missing events, conditions, or fields can mean the API did not return them or the current identity cannot read them.

When something is wrong, the section that explains it comes first: **Storage diagnosis**, **Image pull evidence**, **Diagnosis**, **Rollout diagnosis** or **Configured path**. Supporting sections follow, and sections without a problem come after **Incident summary**. **Profile** comes first only when it reports a failed condition or a related object that is missing or replaced. **Used by** always comes last. A cause is stated once. Other sections that report the same cause link to it, and sections that disagree both stay visible.

**Configured path** of a Service or Ingress describes configured routing and observed endpoint state. KubeCove sends no request, so it does not show whether traffic arrives. A container port declaration is optional, so a target port that no container declares is not proof of a failure. When a finding has Pods, **Rollout change, Events and logs** opens the revisions of their Deployment or StatefulSet, and the Events and logs of each exact Pod for one time. That time starts five minutes before the ReplicaSet was created, or when the oldest listed Pod was created. A change to the Service itself is not dated, and a rollback can reuse an older ReplicaSet.

**Compare resources** on a Service or Ingress also compares the configured paths of both copies. Parts that could not be read are stated and can hide more differences.

**Delivery** and **Storage diagnosis** keep their supporting facts under **Evidence**. Reads that were denied, missing or truncated stay visible while it is closed.

**Storage diagnosis**, **Diagnosis** and **Rollout diagnosis** show a badge beside their heading when they lack evidence. It names what was not read, such as **Partial · Nodes denied**, or says **Partial** when several reads are missing. The section explains each gap.

## Find out why a Pod is Pending or a Job failed

**Diagnosis** appears in Details when the object shows one of these states. It only reads, and it opens the objects it names.

- **Pending Pod**: the scheduler's own message, the Pod's effective requests, its declared constraints and claims, and what each node has left.
- **Workload without its Pods**: the refusal its controller reported and the ResourceQuota it names, with current use.
- **Job**: the reason it failed, its attempts, and the exit code of each failed container that still exists, with **Logs**. If the container restarted, **Logs** opens the previous run, where the failure is.
- **CronJob**: its last runs, matched to their Jobs by owner UID.

Requests, measured use and allocatable are different amounts, and each is labelled with its source. Node room does not predict where a Pod can go, because taints, affinity and volumes are not part of that sum. It counts Pods in every namespace, so it needs permission to list nodes and all Pods. **Not known** lists what could not be read, including Pods that were already deleted. The diagnosis shows when it was read. Select **Refresh** to read it again.

## Inspect metric history

On a supported Pod or workload, expand **Metric history** in **Details**. Choose the time range and check which containers and Pods the chart includes. Prometheus stores the samples. The live reading above comes from the Kubernetes metrics API. Compare use with requests and limits, and check for a previous Pod with the same name.

A gap means samples are missing. If no history is available, check the [provider for this context](https://github.com/Timpan4/kubecove/wiki/Settings-Updates-and-Diagnostics#external-providers) and your permission to read the Pods. A Pod's cost can refer to its owning workload. Check the named owner before attributing the amount to one Pod.

## Read the timeline

Timeline entries use compact, expandable cards with source labels on the card edge. Errors are red, warnings and restarts are yellow, and informational signals are blue. Select an entry to read its original message, condition and state or reported title, and timestamp. A separator divides messages from facts.

Entries run oldest first without same-time groups. The date heading is hidden when all dated entries are from today. Evidence without a timestamp appears separately under **Time not reported**.

Use **Expand all** or **Collapse all** for the current timeline. **Settings > General > Expand timeline by default** controls the initial state across resources and workspaces. It is off initially. Individual entries can still be opened or closed, and changing resources uses the saved default again.

**Logs for this period** opens the Logs tab on the time that the entries cover, with a minute on either side. **Read container logs** in an incident does the same for its evidence. The range stays until you change it in the log view.

## Read logs of several Pods

The Logs tab of a Deployment, StatefulSet or Service reads the app containers of its Pods in one view. Each line names its Pod and container. When a Pod is replaced by one with the same name, both names also show the start of their UID. `#1` after the container means that it had restarted once when its log opened. Point at the name, or open a line in the one-line layout, for the context, namespace, Pod, container, full UID and restart count.

**Pods** lists every Pod and container with its state. Clear a checkbox to leave one out. The other streams keep running. The button counts selected Pods, and the list says how many of their containers are read.

- **Follow new Pods** is on by default and also reads Pods that join the workload. Turn it off to keep to the Pods you see now. A new Pod is then named but not read until you select it.
- A Pod that joins a Deployment or StatefulSet is followed only when its owner UIDs lead to that workload. Otherwise the view says **Owner not verified, so not read**. A Service owns no Pods, so every Pod that matches its selector is followed.
- The view names what it lacks: denied logs, containers that have not started, streams that ended or were cut off, and gaps after a reconnect, with the time of each gap and of each Pod that joined. It also says when Pods could only be matched by labels.
- If the selection leaves out every container of the current Pods, the view says **No selected containers on current Pods.** and **Review Pods** opens the list. While following, a matching container that joins is still read.
- A Pod that is shutting down is read until Kubernetes deletes it. Pods that were already shutting down when the view opened are not read.
- KubeCove reads at most 50 containers at a time and keeps the newest 1,000 lines. A Pod that is shutting down keeps its place until it is gone, so a new Pod can wait during a rollout. The view says when either limit is reached, and how many lines were dropped while it was paused.
- Lines are ordered by timestamp. Clocks differ between nodes, so the order across Pods is approximate. The view says when the timestamps of a container are more than 5 seconds off from when its lines arrive.

## Keep a log stream open

Select **Open in dock** in the Logs tab to move the running stream to the session dock below the page. It keeps its lines, filters and options, and keeps running while you select other resources, close Resource Details or change pages. It stops when you close its tab, leave the workspace or its context, change the kubeconfig source or remote server, or quit. Lines stay in memory only.

A docked stream that ends does not restart by itself. **Reconnect logs** and every changed option first check that the same Pod still exists. Until that check passes, the lines already read stay, with a note on what they were read from. If the Pod was replaced or is gone, the tab says so, and you open logs from the new Pod.

## Choose the right tab

| Tab | Use it for |
| --- | --- |
| **Events** | Review Kubernetes events associated with the exact object. Events expire and may be unavailable. |
| **Logs** | Read supported Pod or container logs. Choose the exact container and relevant time range. **Open in dock** keeps the stream running in the session dock when you leave the resource. |
| **Exec** | Start terminal sessions in an exact Pod and container. The terminal opens here. **Dock** moves it below the page. See [Pod exec, debug containers and files](https://github.com/Timpan4/kubecove/wiki/Pod-Exec). |
| **Forward** | Start a localhost port forward for a supported Pod or selector-backed Service. |
| **Revisions** | Inspect available Deployment revision history and related ReplicaSets. |
| **Argo CD** | Inspect Argo ownership or Application data when available. |
| **Actions** | Scale, pause, restart, roll back, edit containers and metadata, or delete. On a Node, review a drain. Single-object changes show a dry-run review by default. See [Guarded Operations](https://github.com/Timpan4/kubecove/wiki/Guarded-Operations). |
| **YAML** | Read rendered object YAML or enter the guarded edit-and-apply flow. |

Not every tab appears for every kind. For example, Exec and logs need an appropriate Pod/container target; revisions apply to supported workload history; guarded actions support only their documented kind matrix.

## Inspect YAML and Secrets safely

The YAML tab can switch between Kubernetes-style and apply-clean shapes, and between supported encodings. Apply-clean removes server-managed fields for a safer editing base; it is not a copy of the original manifest source.

Secret values remain redacted by default. Any available per-key reveal is transient and limited to the current view. Do not paste revealed values into issues, screenshots, chat, or diagnostics. Connected Argo Secret values remain masked before crossing the backend boundary.

## Follow ownership before changing live state

Use owner metadata, the ownership map, GitOps indicators, and Helm release information to identify a source of truth. A direct Kubernetes action changes the live object; it does not update a Git repository, Argo Application source, or Helm values. A controller can reconcile the direct change away.

For supported mutations, follow [Guarded Operations](https://github.com/Timpan4/kubecove/wiki/Guarded-Operations) or [Edit and apply YAML](https://github.com/Timpan4/kubecove/wiki/Edit-and-Apply-YAML).

## Resolve incomplete details

When Kubernetes denies a read, select **Explain access** where available. Check the exact verb, resource, namespace and identity. A later permission check can differ from the original failure. [Review the decision and retry the read](https://github.com/Timpan4/kubecove/wiki/RBAC-and-Permissions#explain-a-denied-request) after access changes.

- **Loading details**: wait for the exact-object request to finish.
- **Failed to load details**: confirm the object still exists and the current identity can get it.
- **Status loaded; event signals are unavailable**: inspect status, then verify event access separately.
- **None detected** or **None**: no value was found in available data; this is not proof the cluster has no related evidence.
- **Loading Exec** or **Failed to load Exec**: verify Pod/container availability and exec permission, then select **Retry**.

For a broader symptom workflow, open [Troubleshooting](https://github.com/Timpan4/kubecove/wiki/Troubleshooting).
