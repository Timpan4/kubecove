# ADR 0033: Multi-context resource views

## Status

Proposed on 2026-11-09. Accepted by the owner on 2026-11-09.

The [delivery list amendment](#amendment-2026-12-23-cross-context-delivery-list)
was proposed on 2026-12-23. Accepted by the owner on 2026-12-23.

## Context

A workspace stores a primary context and optional cluster-group members. The
Workspace Overview reads every context and summarizes them together. The
Resources view read only the primary context, so objects in the other contexts
were invisible there and could not be opened, inspected or targeted by guarded
operations from that view.

## Decision

The Resources view reads every context of the workspace and shows their
objects in one table.

Reads:

- Each context is read with the existing per-context typed commands. No
  command accepts several contexts, and the Kubernetes access path, client
  intents and ADR 0009 client paths do not change.
- Contexts are read concurrently. Each context's result is kept separately in
  the client and merged only for display, in workspace context order: the
  primary context, then the cluster-group members.
- A context that fails contributes no rows on its first read, or keeps its
  last loaded rows on a refresh, and shows a warning that names the context.
  The other contexts stay visible. If every context fails, the view shows one
  error that names each context.
- Watches are started per context and per kind. A watch event updates only
  rows of its own context.
- ADR 0009 cancellation applies to every context's finite reads. Leaving the
  workspace or changing its contexts cancels them all.

Identity and display:

- A row's identity is its context, API version, kind, namespace and name.
  Objects with the same name in different contexts are different rows and are
  never merged.
- When the workspace has more than one context, the table shows a Context
  column, a Context filter, and includes the context in search. Ownership
  groups, Helm groups and inherited GitOps ownership never cross contexts.

Targets:

- Opening a row reads details, YAML, events, logs and metrics from that row's
  context.
- Every guarded operation, live session and YAML apply started from a row
  targets that row's context. ADR 0004's visible-target rule applies: the
  detail header shows the context when the workspace has more than one, and
  every review or confirmation step names it.
- No operation spans several contexts.

Scope limits:

- GitOps (Argo CD and Flux), Helm, RBAC, Incidents, Usage and the Cluster
  Overview stay primary-context only. Argo CD connected profiles keep ADR
  0013's single-context binding. One exception: a Helm release opened from a
  resource in another workspace context opens the Helm page on that context,
  and the Helm header names it. Any other Helm navigation returns to the
  primary context. A GitOps target from another context selects nothing.
- Ownership map shows one context at a time. A "Map context" select in the map
  panel lists the workspace contexts in workspace order and defaults to the
  primary context. The select appears only when the workspace has more than one
  context. Ownership edges never cross clusters.
- Live sessions may target any workspace context. ADR 0003's scope rule,
  which already keeps sessions whose context is one of the workspace's
  contexts, is unchanged.

## Consequences

Users see and act on every workspace context from one table, with the target
context visible before any change. Read and watch load on the client grows
with the number of contexts; each API server sees the same load as before.
Client code that joins rows by namespace and name alone, such as metrics joins,
watch reconciliation and ownership inheritance, must include the context.
Both clients share acceptance scenarios for the merged view under ADR 0029.

## Amendment 2026-12-23: Cross-context delivery list

Status: accepted by the owner on 2026-12-23 for bounded, read-only lists.

The GitOps page gains an "All deliveries" list. It shows the Argo CD
Applications, Flux Kustomizations and Flux HelmReleases of every workspace
context. The GitOps page itself stays primary-context only.

- Each context is read with the existing typed GitOps detection and list
  commands, at most five per context. The list adds no command, storage or
  watch, and it runs no delivery trace for a row.
- Contexts are read independently. A denied, unreachable or truncated read
  stays visible as a gap that names its context, and the list then says that it
  is incomplete. Rows kept after a failed refresh are marked as an earlier read.
- A row's identity is its context, kind, namespace, name and UID. Opening a row
  shows that object on its own context. If the object was recreated since the
  list was read, the details say that a different object now has the name and
  show both UIDs. This qualifies the scope limit above that a GitOps target from
  another context selects nothing.
- The list is read-only. It starts no operation, and Argo CD connected profiles
  keep ADR 0013's single-context binding.
