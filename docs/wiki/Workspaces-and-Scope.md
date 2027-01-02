# Workspaces and scope

A workspace saves your inspection scope, including the context or cluster group, namespaces, resource kinds, shortcuts, saved Service port-forward presets, and layout. It is not a kubeconfig copy.

![Saved Platform workspace and a new Payments workspace scoped to operations and payments](https://raw.githubusercontent.com/Timpan4/kubecove/main/docs/assets/wiki/workspace-launcher.png)

## Where workspaces are saved

Local and shared-account connections keep saved workspaces on the client. With [server-managed users and workspaces](https://github.com/Timpan4/kubecove/wiki/Remote-Server#check-your-account-and-clusters), KubeCove stores workspaces in Kubernetes under your account. Sign in from another browser or desktop to open them. Settings stay on each device.

Use **Copy to my account** in the browser to bring over earlier local workspaces. On desktop, export before signing in and import afterwards. When devices save different parts of a workspace, KubeCove merges them. If both edit the same part, the first save wins. Check the notice before reapplying your change.

## Discover a kubeconfig

A [remote connection](https://github.com/Timpan4/kubecove/wiki/Remote-Server) uses the server's contexts. For local access, the app reads `$KUBECONFIG` when set; otherwise it follows Kubernetes default discovery at `~/.kube/config` or `%USERPROFILE%\.kube\config`. Settings can select a valid environment variable and add kubeconfig paths.

The frontend receives safe summaries such as configured source labels, paths, warnings, and context names. It does not receive raw kubeconfig contents, tokens, client keys, or certificate data.

## Create, open, edit, or delete

1. On **Workspaces**, select a context. The current context is selected first when available.
2. Enter a name or leave it blank to use the context name.
3. Select namespaces. No selection means all namespaces.
4. Select **Create workspace**. Open a saved workspace with **Open**.
5. Use **Edit** to change its name, primary context, cluster-group members, or namespaces. Use **Delete** to remove the saved workspace.

A workspace may display **Context unavailable** when its primary context or a cluster-group member is absent from the discovered kubeconfig. You can still edit or delete it. The edit form marks missing group members and namespaces **Unavailable**; clear one and save to remove it. On open, the overview identifies unavailable contexts, group members, namespaces, and kinds; available scope remains usable.

In the same browser, tabs share saved workspaces and settings, and each tab follows what another saves. Auto-start and keeping live sessions are the exception: a change there applies to other tabs after a reload, so it never starts or stops their sessions. Turning on **Skip change review** or **Allow YAML force-conflicts**, or turning off **Redact secrets**, also applies to other tabs only after a reload. Restoring one of these safeguards applies at once. An open workspace keeps the scope it was opened with. If another tab changes that scope or deletes the workspace, a notice says so and your page stays open. A deleted workspace is not saved again.

## Choose scope

- **Context** is the primary cluster context used for context-specific discovery and GitOps detection. [All deliveries](https://github.com/Timpan4/kubecove/wiki/GitOps-Argo-CD-and-Flux#compare-deliveries) reads across contexts. Opening a Helm release from a resource follows that resource's context. Opening **Helm** from navigation returns to the primary context.
- **Cluster group** adds one or more contexts to the workspace's resource scope. Resources reads the primary context and every group member together, in one merged table. The group is saved with the workspace. [Fleet](https://github.com/Timpan4/kubecove/wiki/Workspace-Overview#compare-clusters-in-fleet) compares those contexts independently.
- **Namespaces** restrict namespaced resource requests. Leave them empty for all namespaces.
- **Kinds** restrict resource collection. New workspaces use the built-in inspection kinds; editing preserves the existing kind selection.

For example, an operations workspace can use primary context `prod-eu`, group `prod-us`, and namespaces `payments` and `platform`. Resources then lists the matching objects from both `prod-eu` and `prod-us` in one table, each row marked with its context. Resource health and comparisons use the saved multi-context scope.

To compare one workload across contexts, open it, select **Compare resources** and pick the other copy. Above the YAML diff, KubeCove shows the images each side runs, its delivery state, what holds it and its applied and available revisions. It calls a side behind only when both follow the same source and the other side has applied a revision this side has available but not applied. An Argo CD side that found nothing to sync at that revision is not behind.

## Import and export

Use **Export** for one workspace or **Export all** for the saved set. The JSON contains workspace scope, shortcuts, and saved Service port-forward definitions. It deliberately excludes local runtime state and credentials: kubeconfig data, tokens, certificates, timestamps, active session IDs, last-started values, and port-forward errors are not exported.

Use **Import** to load a workspace JSON file, review the preview, then choose an action for every item:

- **Add** imports a new workspace.
- **Add copy** imports a collision with a distinct name and key.
- **Replace** replaces the matching saved workspace.
- **Skip** leaves it unchanged; this is the default for a collision.

A collision matches the shared key first, then the display name. Imports validate the document shape before applying it. Imported saved Service forwards start with idle runtime state; they do not restore an active connection.

## Restore saved port forwards deliberately

A workspace can save a Service port-forward target and local-port preference. On opening a workspace with saved forwards, the app shows a restore notice. Choose **Start saved**, **Review**, or **Skip**. Auto-start is an explicit setting. Saved forwards are removed when you edit the workspace so their context falls outside the new scope.

Next: [use the workspace overview](https://github.com/Timpan4/kubecove/wiki/Workspace-Overview).
