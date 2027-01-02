# KubeCove

Use KubeCove to investigate Kubernetes workloads, compare clusters and review changes. Run the native desktop app with your kubeconfig, or connect to a KubeCove server from the desktop app or a browser.

The web client below shows sample data from two namespaces.

![Ownership map and resource table for the operations and payments namespaces, grouped by owner and kind](https://raw.githubusercontent.com/Timpan4/kubecove/main/docs/assets/resources-view.png)

## Start

1. For local access, [install the desktop app](https://github.com/Timpan4/kubecove/wiki/Install-and-Update) and make a context available through `KUBECONFIG` or your default kubeconfig. For remote access, [connect to a server](https://github.com/Timpan4/kubecove/wiki/Remote-Server) and check **Settings → Account** to see which identity Kubernetes uses.
2. [Create a workspace](https://github.com/Timpan4/kubecove/wiki/Workspaces-and-Scope). Choose a context, then narrow the namespace and resource scope. Add more contexts to compare them in **Fleet**.
3. Open a resource. Check its owner, events, logs and deployment history before changing it. For a managed workload, follow the owner to the source of the desired state.

## Safety boundary

Browsing resources does not change them. Before you act, check the context, namespace, target and effect. A [Plan](https://github.com/Timpan4/kubecove/wiki/Guarded-Operations#review-a-plan) can change several objects. If a run stops, earlier changes can remain. Check the result for each object before retrying.

[Pod exec](https://github.com/Timpan4/kubecove/wiki/Pod-Exec) runs commands inside a container. [Port forwarding](https://github.com/Timpan4/kubecove/wiki/Port-Forwarding) opens a loopback listener. Both give access beyond reading resource details. Review the [data and credential boundaries](https://github.com/Timpan4/kubecove/wiki/Safety-Data-and-Architecture) before sharing a server or enabling an integration.

## Start and navigate

- [Install and update the desktop app](https://github.com/Timpan4/kubecove/wiki/Install-and-Update)
- [Install the server](https://github.com/Timpan4/kubecove/wiki/Server-Installation) and [connect a client](https://github.com/Timpan4/kubecove/wiki/Remote-Server)
- [Create a workspace and choose scope](https://github.com/Timpan4/kubecove/wiki/Workspaces-and-Scope)
- [Compare clusters and review costs](https://github.com/Timpan4/kubecove/wiki/Workspace-Overview)
- [Browse Kubernetes resources](https://github.com/Timpan4/kubecove/wiki/Resource-Browser)
- [Inspect resource details](https://github.com/Timpan4/kubecove/wiki/Resource-Details)

## Inspect

- [Investigate incidents](https://github.com/Timpan4/kubecove/wiki/Incidents)
- [Inspect and manage Argo CD and Flux](https://github.com/Timpan4/kubecove/wiki/GitOps-Argo-CD-and-Flux)
- [Compare and manage Helm releases](https://github.com/Timpan4/kubecove/wiki/Helm-Reconciliation)
- [Review RBAC and permissions](https://github.com/Timpan4/kubecove/wiki/RBAC-and-Permissions)
- [Connect AI agents to read-only tools](https://github.com/Timpan4/kubecove/wiki/AI-Agents-MCP)

## Operate safely

- [Review resource changes, bulk actions and Node drain](https://github.com/Timpan4/kubecove/wiki/Guarded-Operations)
- [Edit YAML or preview a manifest project](https://github.com/Timpan4/kubecove/wiki/Edit-and-Apply-YAML)
- [Open a shell, debug a Pod or transfer files](https://github.com/Timpan4/kubecove/wiki/Pod-Exec)
- [Start and manage a port forward](https://github.com/Timpan4/kubecove/wiki/Port-Forwarding)

## Configure and troubleshoot

- [Use Settings, updates, and diagnostics](https://github.com/Timpan4/kubecove/wiki/Settings-Updates-and-Diagnostics)
- [Understand safety, data handling, and architecture](https://github.com/Timpan4/kubecove/wiki/Safety-Data-and-Architecture)
- [Troubleshoot common symptoms](https://github.com/Timpan4/kubecove/wiki/Troubleshooting)
- [Look up KubeCove terms](https://github.com/Timpan4/kubecove/wiki/Glossary)

## Help and documentation

- [Report a product issue](https://github.com/Timpan4/kubecove/issues)
- [Report a documentation gap or error](https://github.com/Timpan4/kubecove/issues/new?template=documentation.yml)
- [Report a vulnerability privately](https://github.com/Timpan4/kubecove/security/policy)
