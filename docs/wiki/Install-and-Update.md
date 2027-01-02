# Install and update

## Install

1. Open the [latest release installers](https://github.com/Timpan4/kubecove/releases/latest).
2. Download the artifact for your platform:
   - macOS on Apple silicon: `kubecove_*_aarch64.dmg`
   - Windows x64: `kubecove_*_x64-setup.exe`
   - Linux x64: `kubecove_*_x86_64.AppImage`
3. Install and launch the app.

There is no Intel macOS build. Release 0.15.2 was the last with separate Tauri installers and the side-by-side **KubeCove GPUI** client. Those installs update to 0.15.2 and then to the current KubeCove like any other update. Release 0.15.1 was withdrawn: if you run 0.15.1, install the current release from the release page once. Tauri installs from a .deb or .rpm package also need the AppImage from the release page.

The AppImage needs glibc 2.39 or newer: Ubuntu 24.04, Debian 13, Fedora 40 or a later release. Releases 0.16.0 through 0.18.0 needed glibc 2.43.

<!-- kubernetes-versions -->
KubeCove supports Kubernetes **1.32 through 1.38**. We test per-user access against each real API server. From 1.38 we also test Fleet reads after removal of `resource.k8s.io/v1beta1`.

- **Full cluster validation** runs on 1.36 and 1.37 with workloads, networking and storage.
- **API server validation only** covers 1.32, 1.33, 1.34, 1.35, and 1.38.
- Kind validation is pending for 1.38.
<!-- /kubernetes-versions -->

The Helm chart's read-only profile requires Kubernetes 1.36 or later with constrained impersonation enabled.

We use the [Amazon EKS](https://docs.aws.amazon.com/eks/latest/userguide/kubernetes-versions.html) and [Azure AKS](https://learn.microsoft.com/en-us/azure/aks/supported-kubernetes-versions) support calendars to decide how long to test older versions. Check your provider's policy or the [upstream Kubernetes schedule](https://kubernetes.io/releases/) for security updates.

Beta installers are not OS-signed. macOS may require **Open** from the contextual menu or approval in System Settings. Windows SmartScreen may require **More info** then **Run anyway**. An AppImage may need:

```sh
chmod +x kubecove_*.AppImage
```

To run KubeCove on a remote host instead, see [Install the server](https://github.com/Timpan4/kubecove/wiki/Server-Installation).

Release installers include kubeconform for schema checks and a Helm rendering engine for [release changes](https://github.com/Timpan4/kubecove/wiki/Helm-Reconciliation#change-a-release). They do not include cluster credentials, kubeconfig exec plugins or the `kubectl`, Helm and GitOps command-line tools.

### Nix

On Linux with Nix, run a checkout from its repository root:

```sh
nix run
```

Run a tagged release by replacing `X.Y.Z` with its version:

```sh
nix run github:Timpan4/kubecove/app-vX.Y.Z
```

Nix builds do not use the in-app updater. Select a newer release tag to update.

### Windows installer migration

Windows releases use the NSIS setup executable so manual installation and in-app updates use the same installer path. If an older MSI installation is present, Windows can prompt once to remove it. Uninstall that MSI, install the NSIS setup executable, and later updates do not need the migration.

## First launch

If you use a [remote server](https://github.com/Timpan4/kubecove/wiki/Remote-Server#connect-from-the-desktop-app), connect in **Settings → Remote server**. Your computer does not need its own cluster credentials.

For local access, the workspace launcher discovers contexts from `$KUBECONFIG`; if it is unset, Kubernetes default discovery uses `~/.kube/config` (or `%USERPROFILE%\.kube\config` on Windows). Select a readable context, optionally narrow namespaces, and create a workspace. A missing or unreadable kubeconfig is reported instead of exposing its contents.

For a different source, open Settings and choose a valid environment-variable name or add kubeconfig paths. The interface receives source summaries and context names, not raw kubeconfig data, tokens, or certificates.

Continue with [workspaces and scope](https://github.com/Timpan4/kubecove/wiki/Workspaces-and-Scope).

## Exec credential plugins

KubeCove uses the exec credential plugin configured in your kubeconfig, including
`kubectl oidc-login get-token` with Krew-installed oidc-login. Install and configure
the plugin yourself. It owns provider login, browser interaction, and token caching.
KubeCove does not bundle or manage plugins.

Commands use KubeCove's process environment and the kubeconfig's `exec.env` entries.
A desktop launcher can have a different `PATH` from your terminal. On Linux and
macOS, KubeCove recovers PATH once from your configured `SHELL` when a local
credential plugin needs it. It appends missing absolute shell directories after
inherited directories and passes that PATH only to the plugin and its children.
An explicit `exec.env.PATH` takes precedence. Shell startup is asynchronous;
cancelling the initializing read requests termination of the shell probe, though
programs started by shell configuration can outlive it.
The probe uses the existing 30-second Kubernetes read timeout. If it expires,
KubeCove retains inherited lookup for this process, including operation and live
clients.
Windows and remote servers retain their inherited environment. For Krew,
ensure both `kubectl` and the Krew bin directory are available to that environment.
Alternatively, set `exec.command` to the absolute path of the installed
`kubectl-oidc_login` executable and pass `get-token` followed by your existing
provider arguments. An explicit `PATH` in `exec.env` must include all directories
the plugin needs; shell variable expansion does not apply there.

If authentication fails, check the same context in a terminal, resolve the plugin's
error, then retry in KubeCove. App errors omit plugin arguments, environment values,
and captured output. On macOS and Linux, a plugin configured to inherit stderr can still
write to the launching terminal. The Windows app has no console, so it cannot show a
login code or question that a plugin prints. Sign in once in a terminal, then retry in
KubeCove. Plugins that open a browser are not affected. Workspace switching stops waiting on finite requests, but does
not terminate an already running plugin or its browser window.

For remote connections, operator-configured plugins execute on the server host
with that host's environment. KubeCove does not forward their browser login to your
computer. Server OIDC sign-in and forwarded-user credentials are separate features.

## Update

Release-channel builds check the published update feed at launch and from the update control in the app header or Settings. Development and ad hoc builds use the development channel and do not check for updates.

When an update is available, review the release notes, select **Install**, wait for the download and installer step to finish, then select **Relaunch**. Relaunching is required to complete the update. If the check or install fails, use the reported error and retry after resolving the network or platform issue.

For a clean reinstall or a platform-specific artifact, use the [latest release installers](https://github.com/Timpan4/kubecove/releases/latest).
