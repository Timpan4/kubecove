# ADR 0045: Multi-object Plans

## Status

Accepted on 2026-12-24 under the owner's delegation for roadmap Waves 2 and 3.

This record adds reviewed changes to several objects under [ADR 0004](0004-guarded-cluster-operations.md). [ADR 0006](0006-guarded-selected-resource-yaml-apply.md) and [ADR 0024](0024-resource-actions-review.md) still govern changes to one selected object. Node drain (ADR 0046) and manifest input with Kustomize (ADR 0047) use this Plan and have their own records.

## Context

A session holds one pending review ([ADR 0024](0024-resource-actions-review.md)), and a new preview replaces it. Applying a folder of manifests, restarting ten Deployments or draining a Node therefore cannot be built from single reviews. Kubernetes has no transaction across objects, so some items can succeed while others fail.

Alternatives:

- **Loop over single reviews in the client.** The user would confirm each object, or the client would confirm for them. A closed browser tab would leave no record of what was sent.
- **One review that promises all or nothing.** Kubernetes cannot give that. A rollback is another set of writes that can fail too.
- **One review with an outcome per object.** Chosen.

## Decision

### Plan

A Plan names every object it can touch, in execution order, before anything is written. Rust reads, renders and orders the targets. The review binds:

- the kubeconfig source, the context and the connection fingerprint
- a SHA-256 digest over the input, the failure policy and the ordered targets
- for each item the exact request, the UID, the resourceVersion and the normalized dry-run result

Each item is checked with a SelfSubjectAccessReview and a server dry run. It is then Ready, Unchanged, Excluded, Denied, Blocked or Unavailable, with a reason. An item that could not be checked is never shown as unchanged. A Plan holds at most 500 items and names an object once.

A Plan can be confirmed only when at least one item is Ready and none is Denied, Blocked or Unavailable. A bulk action is the exception: the objects in it do not depend on each other, so those items are listed as not sent and the others can run.

Reviews follow [ADR 0037](0037-session-revocation-and-action-authorization.md): one pending Plan per session, five minutes, single use. The client confirms with the review ID and nothing else.

### Operations

| Operation | Request |
| --- | --- |
| Create | Create as field manager `kubecove`. It fails when the object exists |
| Apply | Server-side apply as `kubecove` with the reviewed UID and resourceVersion. A conflict with another manager blocks the item and names that manager. It never creates an object. See [Field managers](#field-managers) |
| Edit, restart, pause, resume, cordon | Merge patch with the reviewed UID and resourceVersion |
| Delete | Delete with the reviewed UID and resourceVersion as preconditions. For a Secret see [Secrets](#secrets) |
| Evict | Eviction with the reviewed UID as precondition |
| Sealed Secret write | Create or merge patch of one Secret, only for GitOps administration (ADR 0054). See [Secrets](#secrets) |

### Manifests

Creating uses the list of ADR 0041: Pod, Deployment, StatefulSet, DaemonSet, Job, CronJob, Service, Ingress, ConfigMap, PersistentVolumeClaim and Namespace. Applying to an existing object uses the kinds of ADR 0006, without Secret. Other kinds are Blocked. This includes RBAC objects, admission configuration, CRDs and custom resources.

A Namespace can be created but never changed. An existing one does not stop the Plan. It is Unchanged when it already has every field that the file sets. Otherwise it is Excluded, and the reason says that the edits in the file are not applied. KubeCove compares the file with the live object and sends no dry run, so a value that the server would normalize can show as an edit.

Items run in this order, and by file order inside a group: Namespace, CRD, configuration, Service, workload, other. CRDs have a place in the order, but the list above refuses them.

The server cannot dry-run an object in a Namespace that the same Plan creates. Such an item is Ready with a partial preview, and is dry-run right before it is created. Values that Kubernetes assigns on create, such as a Service address, are masked and not compared.

### Field managers

Kubernetes [identifies a field manager](https://kubernetes.io/docs/reference/using-api/server-side-apply/#managers) by its name and by its operation. A create counts as `Update`, a server-side apply as `Apply`. The fields of an object that a Plan created therefore belong to `kubecove` with `Update`, and a later apply as `kubecove` conflicts with them.

Such an apply is forced, but only when all of this holds:

1. The unforced dry run answered with a field manager conflict.
2. The `managedFields` of the live object at the reviewed resourceVersion have an entry for `kubecove` with `Update`, and every entry can be read.
3. In the forced dry run, every other manager still owns every field it owned before. The API server removes exactly the conflicting fields from their owners, so a lost field means a conflict with that manager. The item is then Blocked with the first answer.

The decision never reads the error message. The forced request has the UID and the resourceVersion in its body, so Kubernetes refuses it after any other change. The run repeats the forced dry run and check 3, and then sends the same request once. An object without `managedFields` is never forced.

Alternatives:

- **Create with server-side apply.** The fields would belong to `Apply` from the start. But an apply also changes an object that appeared after the review, and Kubernetes documents no precondition that the object must not exist.
- **Move the `Update` entry to `Apply` first, as `kubectl` does.** This is a second write for one item, and its own failure would need another outcome.
- **Always force.** It takes fields from controllers and other tools.

An apply [removes only fields that an earlier apply set](https://kubernetes.io/docs/reference/using-api/server-side-apply/#using-server-side-apply-in-a-controller). A field that was set by the create stays when it leaves the file. The review names such data keys, labels, annotations and list items, and does not say that the object matches. Other fields are not named, because they cannot be told apart from defaults.

All users of KubeCove share the manager name `kubecove`. A Plan can therefore take a field that another user set through KubeCove. The review shows the old and new value.

### Bulk actions

One action of ADR 0024 runs on the selected objects: replicas, restart, pause, resume or delete. Each object must support the action. Rollback is left out, because every object needs its own revision.

### Secrets

Manifests, bulk actions and drains never change or delete a Secret. The YAML of other objects is redacted like in the resource views.

GitOps administration can create or patch a Secret that holds a credential for a tool, such as an Argo CD repository. The user selects the Secret that already holds the credential, and never sends the value to KubeCove. This sealed write has its own rules:

- The review checks everything except the credential in a server dry run. It shows no YAML and says that Secret values are not shown.
- The credential is read inside the confirmed write, after every other check. When its source is not the reviewed one, nothing is written.
- The credential can only add keys. It cannot replace a reviewed field.
- No Secret value is kept in the review, its digest, an outcome, a log or an error. An error shows only the status and a known Kubernetes reason, because the message of an admission webhook can repeat the request.
- The live write asks Kubernetes to answer with metadata only.

GitOps administration can also delete a Secret, to remove a repository or destination from Argo CD. This is allowed only when the live Secret has the label `argocd.argoproj.io/secret-type` with the value `repository`, `repo-creds` or `cluster`. Right before the write, Rust reads the metadata again and requires the same UID, resourceVersion and label value. The delete sends the UID and resourceVersion as preconditions. It shows no YAML, and its answers and errors follow the rules above. Every other deletion of a Secret is refused.

### Run

`start_plan` consumes the review, repeats the connection check and an optional check of the domain, such as an unchanged set of targets. It then returns, and the run goes on in the backend session. For each item Rust:

1. builds a client for the reviewed connection
2. reads the object and compares UID and resourceVersion
3. repeats the dry run and compares the result
4. repeats the permission check
5. reads the credential, for a sealed Secret write
6. checks that the session has not ended
7. sends one write

Any difference means that nothing is written for that item. The five-minute limit covers the start. Items that run later rely on the checks above.

| Outcome | Meaning |
| --- | --- |
| Applied | The API server accepted the write. It does not say that a workload is healthy |
| Failed | Nothing was written |
| Unconfirmed | It was sent, and no clear answer came back. It is never sent again |
| Not started | The Plan stopped before it |

After a failed item the Plan stops, or continues if the user chose that. It always stops after an unconfirmed item, after a failed item that later ones need, such as the cordon in a drain, and when the connection changed.

Only an eviction is tried again, and only after a 429, which proves that nothing was stored. After an accepted eviction the run waits until the Pod with that UID is gone.

### Stop, reconnect and end of session

A stop starts no further item. The request in flight finishes. An eviction that Kubernetes still refuses is given up.

The run belongs to the backend session and has the ID of its review. A client that lost the connection or the answer reads the run again and never confirms twice. A session runs at most 4 Plans at once and keeps the last 16 runs in memory. Nothing is stored on disk.

When the session ends, nothing more is sent. The run and its results are gone with it.

## Consequences

- A Plan can end with some objects changed. The clients show each outcome and never say that a Plan succeeded or failed as a whole.
- A busy object changes its resourceVersion often, so its item can go stale and fail. The user reviews again.
- With a forwarded OIDC token, a token refresh changes the connection fingerprint. A long run then stops at the next item, and a wait for an evicted Pod can end as unconfirmed. With impersonation ([ADR 0056](0056-kubernetes-native-users-and-access.md)) the fingerprint holds the person instead of the token, so a refresh does not stop the run.
- Every item is written as the signed-in person. A deployment's read-only cap denies the item in the review with its own reason. When the person is blocked or signs out everywhere, their run ends and nothing more is written.
- An admission webhook that adds a random value fails the comparison, so its item is not sent.
- The review of a sealed write cannot find a problem that depends on the credential. A Secret type that requires the credential's key fails its dry run, so such a type cannot be used.
- After a restart of the backend there is no record of a run. A new review shows the current state.
- MCP stays read-only and gets none of these commands.

## Failure modes to verify

- An object, a permission, a dry-run result or the connection changed after the review, and something is still written.
- A review is started twice, or a lost answer is sent again.
- A Plan goes on after an unconfirmed item.
- An eviction is repeated after it was accepted, or reaches a new Pod with the same name.
- A closed session sends another item.
- An apply takes a field from another manager, or a created object cannot be changed again.
- A Secret without the Argo CD label is deleted.
- A Secret or a redacted value reaches a client, a log or an error, or a refused object is reported as changed.
