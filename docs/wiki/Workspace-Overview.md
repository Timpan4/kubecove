# Workspace overview

The overview is the starting surface for an open workspace. It keeps the saved context or cluster group, namespace scope, and resource kinds visible while fetching live cluster state.

![Workspace health and workloads that need attention across all namespaces](https://raw.githubusercontent.com/Timpan4/kubecove/main/docs/assets/workspace-overview.png)

## Read health first

**Resource Health** counts live resources in the saved scope:

- Total
- Healthy
- Needs attention
- Degraded
- Unknown
- Not evaluated

When needs-attention, degraded, or restart evidence exists, use the incident shortcuts to open the matching [incident queue](https://github.com/Timpan4/kubecove/wiki/Incidents). Restart evidence is separate from the health-state counts. A resource-load failure is shown as partial data rather than treated as healthy.

If saved scope is no longer available, the overview identifies the missing primary context, cluster-group members, namespaces, or kinds. It does not silently widen a namespace-scoped workspace; available scope continues to load.

## Compare clusters in Fleet

Open **Fleet** in a workspace with a [cluster group](https://github.com/Timpan4/kubecove/wiki/Workspaces-and-Scope#choose-scope). Choose a baseline and compare Kubernetes versions, unavailable workloads, Node readiness and CPU and memory requests. Environment and team labels help filter the list. Open a finding to inspect the exact object in its context.

- Each context loads independently. An unreachable cluster or unreadable namespace leaves a gap. Unknown values cannot establish that two clusters match.
- For an upgrade, distinguish an API version the server serves, an installed kind, stored objects and evidence of actual use. Check the affected resources before upgrading.
- Review certificate end dates. **Read TLS Secrets** is optional. The Kubernetes response includes private keys in backend memory and the read can be audited. Only the dates and object information reach the view. Consent covers refreshes until you leave the page. A date alone cannot establish trust.

## Review cost allocation

Expand **Cost allocation** on **Workspace Overview**. Choose the context, time range and grouping, then check the [OpenCost provider](https://github.com/Timpan4/kubecove/wiki/Settings-Updates-and-Diagnostics#external-providers), reported currency, idle cost and missing intervals. A partial window covers only the intervals returned. Missing prices do not mean zero cost. Without OpenCost you can still inspect CPU and memory quantities.

## Return to a route

Use these routes to continue investigating.

- **Resources** opens the resource browser in the saved workspace scope.
- **Workspaces** returns to the launcher.
- Open **Live Sessions** to manage running sessions and saved Service forwards.
- **Incidents** opens the incident queue.

Use [the resource browser](https://github.com/Timpan4/kubecove/wiki/Resource-Browser) to narrow further, inspect details, or open an incident from a specific resource.

## Resume focused work

**Shortcuts** are generated from saved scope and can open Resources, selected namespaces, comparisons, or an Argo application. **Pinned** lists resources you explicitly saved. **Recent** lists explicitly opened namespaces, applications, and resources; it keeps up to eight distinct entries.

A cluster group produces a context comparison shortcut. Two or more selected namespaces produce a namespace comparison shortcut. The comparison cards show the live health split for each side.

## Check GitOps inventory

The **GitOps** panel detects Argo CD and Flux in the primary context. When detected, it shows:

- Argo CD application count and out-of-sync count
- Flux resource count

Select **Open GitOps** to inspect the inventory. Detection or inventory failures remain visible as partial failures; they do not imply an empty inventory. See [GitOps: Argo CD and Flux](https://github.com/Timpan4/kubecove/wiki/GitOps-Argo-CD-and-Flux) for transport and operation boundaries.
