# ADR 0051: Drafts and reviewed changes of GitOps definitions

## Status

Accepted on 2026-12-24 under the owner's delegation for roadmap Waves 2 and 3.

It holds three separate choices. The first can ship without the others.

1. **Drafts, preview and export.** Nothing is written.
2. **Reviewed direct change** of a definition that no controller or source claims.
3. **Reviewed retirement** of such a definition, with a choice to remove or keep what it delivered.

If only the first is accepted, `review_gitops_definition` is left out. The other three commands do not depend on it.

## Context

An Application, an ApplicationSet or a Flux Kustomization decides what many other objects do. A small edit can add a tenant, move a workload to another cluster or delete everything that an Application delivered. Teams want to see that before they commit it, and sometimes have no source to commit it to.

KubeCove already inspects these objects and runs reviewed operations on them ([ADR 0013](0013-argocd-connected-inspection-and-operations.md), [ADR 0039](0039-guarded-flux-operations.md)). Neither covers a change to a spec. ADR 0013 excludes spec editing and deletes for its operations. This record adds them as separate operations, and leaves those of ADR 0013 as they are.

## Decision

### Kinds

- Argo CD: Application, ApplicationSet and AppProject.
- Flux: the source, Kustomization, HelmRelease, image and notification kinds.

A draft holds definitions of one provider, in at most 20 files. Every other kind is refused. This includes a Secret, whose content is not repeated in the error. A draft references an existing Secret by name. An address with credentials in it is an error. This covers a user, except for `git` and any SSH user without a password, and a query or fragment that does more than select content. A query counts only in the address of a repository, chart or bucket, not in Helm values.

A draft of an Application with a top-level `operation` is an error, because Argo CD would sync it as soon as it is stored. A draft made from a live Application leaves a pending one out.

YAML aliases count at their expanded size. A draft that grows past 1 MiB that way is refused before it is parsed.

Token material in an address is hidden in every preview, difference, Plan item and error: the user, unless it is one of those names, a query, and the path of a webhook. The address of a Flux notification Provider counts as a webhook unless its type names a repository. A draft made from a live definition gets a placeholder instead, with a note to supply the value, best through `secretRef`. A placeholder cannot be written. A value that the user typed stays in their own export.

### Where to change it

Rust establishes the route of every live definition before it offers a change:

| Route | Meaning | Direct change |
| --- | --- | --- |
| Direct | Nothing claims it | Offered |
| Generated | An ApplicationSet, a Flux Operator ResourceSet or FluxInstance, or another controller owns it | Never. The parent is named. |
| Source managed | Argo CD or Flux applies it from a source, or a Helm release installs it | Never. The parent, repository and path are named, or the release. |
| Unknown | The owner could not be established | Never |

Export stays available for all of them.

Flux Operator sets no owner reference. It is recognized by its labels `resourceset.fluxcd.controlplane.io/name` and `fluxcd.controlplane.io/name`, with their namespace labels. An owner reference that names no controller gives an unknown route.

Argo CD can track by `app.kubernetes.io/instance` alone, and most charts set that label too. It counts only when an Application reports the object among its resources. If the Applications cannot be read, the route is unknown and a direct change is not offered. A user without that permission loses the direct change of a labelled definition, because KubeCove cannot rule out that Argo CD resets it.

### What a preview says

A preview lists the definitions, their children or consumers and the delivered objects, each as added, changed, removed, preserved, unchanged or unknown. It includes the destination, and the rollout step if there is one.

Each difference names how it is known:

- **Controller report**: Argo CD or Flux says so.
- **Local render**: KubeCove evaluated the inputs that the preview lists.
- **Server dry run**: the API server answered. Controllers were not involved.
- **Live object**: read from the cluster.

A part that could not be compared is listed with its reason, and its patch is withheld. When a target can be missing, the target set is marked incomplete and only export is offered. KubeCove runs no plugin, fetches no source or chart, and never decrypts anything for a preview.

### ApplicationSet generators

KubeCove evaluates list generators, and matrices of two of them, when the templates use plain parameters. The result follows the Argo CD v3.4 source, including its finalizer, policy and preserved fields. Everything else is marked as needing a server: other generators, selectors, generator templates, `templatePatch`, template functions, a matrix whose second generator uses the first, and a matrix more than one level inside another.

The server is shared, so one preview must not use up its memory. An ApplicationSet with more than 500 Applications, or with more than 32 MiB of parameters and rendered Applications, also needs a server. Both limits are checked before anything is built. This costs the local preview of very large sets.

Such an ApplicationSet is sent to Argo CD's `POST /api/v1/applicationsets/generate` only when the user chose a connected server for this preview. The endpoint stores nothing. The connection has to match the context and workspace, as in ADR 0013, and Argo CD checks the user's permission to create the ApplicationSet. Its generators can make Argo CD read Git, clusters or other services with Argo CD's credentials. KubeCove never picks a connection itself, and never falls back from a failed one.

A policy on the ApplicationSet controller can replace the one in the spec, also when the spec sets none. KubeCove cannot read it. It says so when a live Application would change or go, and at the retirement of an ApplicationSet with its finalizer, because the policy then decides whether the Applications stay.

### Direct change

A direct change is a Plan with the shared review, confirmation and run. Rust keeps the review. The client gets a review ID.

- A new definition is a create. A live one gets a JSON merge patch of its labels, annotations and spec, bound to its UID and resourceVersion. Server-side apply is not used, because it would not remove a field that another manager owns.
- Finalizers never change this way. They decide what a deletion removes, so only a retirement touches them.
- The review computes the preview again and refuses another target set than the one the user read.
- The start computes it once more, before the first write. A new tenant or consumer is not an item of the Plan, so checks per item cannot find it. If anything differs, nothing is written and the review is used up.
- A draft that holds a source and its consumers writes the source first. Equal ranks keep the order of the files.
- Status updates do not count as a difference, except for the artifact of a Flux source. It is a pinned input, so a new one ends the review. The digest covers UID, labels, owners, finalizers, deletion and spec.
- The run stops at the first failure. It is not atomic, and every object reports its own outcome. A lost answer is unconfirmed and is not sent again.
- "Stored" is the only claim. The controller acts afterwards.

### Retirement

Both ways are always compared, with what each removes and keeps, the finalizers, a parent that would create the object again, and shared consumers.

| Definition | Remove what it delivered | Keep what it delivered |
| --- | --- | --- |
| Application | Needs the resources finalizer | Needs that finalizer to be absent |
| ApplicationSet | Background deletion | Deletion with Kubernetes' `Orphan` policy |
| AppProject | Blocked while an Application uses it | Not offered, because it delivers nothing |
| Flux Kustomization | Follows prune and the deletion policy | Needs a deletion policy that keeps the objects |
| Flux HelmRelease | Follows its uninstall settings | Needs `suspend: true` first, because it has no deletion policy. Flux does not uninstall a suspended release. |
| Other Flux kinds | Blocked while a definition uses it | Not offered, because it delivers nothing |

One review holds one write to an object. When a finalizer or policy has to change first, that is its own review. The deletion is a second one, made after the controller could observe the change.

KubeCove blocks a way that the controller would not follow. Examples are an ApplicationSet policy that keeps Applications, and the deletion order `Reverse`, which deletes them.

Argo CD also keeps an object with the sync option `Delete=false`. KubeCove does not read every delivered object for it, so that list is marked as incomplete.

An Application that has not reported what it delivered makes the preview partial and is named. This also holds for each Application that goes with its ApplicationSet. Argo CD leaves the report out for an Application that delivered nothing, so that one is named too.

## Consequences

- A review of a definition whose status changes often can expire early, because the write is bound to the resourceVersion. The user reviews again.
- Rules that KubeCove evaluates itself can fall behind Argo CD. They are written against v3.4 and covered by tests. An uncertain rule is reported as unchecked instead of allowed.
- The MCP server gets none of these commands.

## Failure modes to verify

- A target set is shown as complete when a list was denied or a generator was not evaluated.
- A tenant that appears after the review is deleted or changed anyway.
- A generated or source-managed definition gets a direct write.
- A project rule is read more loosely than Argo CD reads it.
- Keeping what an Application delivered deletes it.
- A Secret value or a credential from an address reaches a client, an error or an export.
