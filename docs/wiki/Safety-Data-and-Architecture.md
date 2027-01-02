# Safety, data handling, and architecture

The native GPUI desktop app can use a local Rust backend or connect to a [remote server](https://github.com/Timpan4/kubecove/wiki/Remote-Server). The Svelte browser client uses the server. Check **Settings → Account** before acting to see whose permissions apply.

```mermaid
flowchart LR
    Desktop[GPUI desktop] -->|Local| Local[Local Rust backend]
    Desktop -->|Remote| Server[kubecove-server]
    Browser[Svelte browser client] -->|HTTP and WebSocket| Server
    Local --> API[Kubernetes API]
    Server --> API
    Local -->|Optional| Argo[Argo CD API]
    Server -->|Optional| Argo
```

## Local data

Local settings include display, YAML, live-session and Secret-redaction preferences. [Workspace storage](https://github.com/Timpan4/kubecove/wiki/Workspaces-and-Scope#where-workspaces-are-saved) depends on the connection. In per-user mode, workspace names, port-forward targets and RBAC notes follow your account. Argo CD credentials are not stored in settings.

Kubeconfig source settings are stored in the application configuration: the selected environment-variable name, the added file paths, and the source-label preference. Kubeconfig files, client credentials, tokens, and certificates stay in the backend and are not returned to the interface.

The desktop app writes internal errors and failed starts to `crash.log` in the same configuration folder, and keeps at most one older file, `crash.old.log`. An entry holds the time, app version, system and source location. It holds the error message only when that message is fixed text in the app or describes a failed start, because other messages can quote cluster data. KubeCove does not send the file anywhere.

On desktop, export a workspace through the native file dialog. An exported file holds operational metadata such as context and namespace names, so read it before sharing it.

## Credentials and Argo CD

Argo CD connections are set up per workspace from the GitOps view or from Application details. A server profile can be saved without a credential. **Remember credential in native keyring** stores the credential in the operating-system keyring and reconnects when the workspace opens. Without it, the credential lasts for the session only.

HTTPS through a cluster Service accepts only the certificate fingerprint you confirmed. The fingerprint is stored with a remembered credential. For an external URL, custom CA material and invalid-certificate acceptance last for the session only. Accepting invalid certificates turns off certificate validation for that session, so use it only to diagnose a server you trust, then disconnect.

The Argo CD API and the Kubernetes CRDs are separate transports. Connected inspection can fall back to Kubernetes when a required connected read fails. The result then shows the connected failure and that the data came from Kubernetes. A reviewed operation does not switch transports after confirmation.

## Secrets

Secret values are redacted by default in resource details and YAML. A reveal reads one selected Secret key through the backend. Reveal a value only when you are authorized to, and do not copy it into logs, tickets, or shared reports.

Selected-resource YAML apply blocks core `v1` Secrets, because applying redacted values could overwrite live data. Secret fields from a connected Argo CD server stay redacted.

## Files and external services

- A [manifest project](https://github.com/Timpan4/kubecove/wiki/Edit-and-Apply-YAML#preview-a-manifest-project) uses the files you select. A remote backend receives their contents. Check the folder for private material even when you only intend to render locally defined YAML.
- [Container file transfers](https://github.com/Timpan4/kubecove/wiki/Pod-Exec#transfer-files) use Pod exec. A remote server streams the bytes between the client and the container. A copied file can hold credentials even if it is outside a Secret mount.
- [External providers](https://github.com/Timpan4/kubecove/wiki/Settings-Updates-and-Diagnostics#external-providers) can hold data for several clusters. Check the context and cluster labels before relying on history or cost data.
- The optional [MCP endpoint](https://github.com/Timpan4/kubecove/wiki/AI-Agents-MCP) is read-only. Protect its token because logs and ConfigMaps can still contain sensitive data.

## Diagnostics and reports

Diagnostics are off by default, bounded, and held in memory. Clearing them removes the collected frontend and backend events. A copied latency report redacts identifiers unless you select **Include identifiers**. Review a copied report before sending it outside a trusted support channel.

## Local listeners and the desktop boundary

[Port forwards](https://github.com/Timpan4/kubecove/wiki/Port-Forwarding) listen on loopback. Other processes on that host can reach the port. The desktop app listens on your computer. Browser sessions listen on the server.

The desktop calls a typed Rust interface. Remote clients use authenticated server requests. The backend checks the operation and target and keeps raw kubeconfig contents out of the interface. [Pod exec](https://github.com/Timpan4/kubecove/wiki/Pod-Exec) starts a process in a selected container. It does not open a shell on the desktop or server host.

## Report an issue safely

Open a [documentation issue](https://github.com/Timpan4/kubecove/issues/new?template=documentation.yml) or a [product issue](https://github.com/Timpan4/kubecove/issues) with the symptom, the sanitized context, the operation, and reproduction steps. Remove Secret values, tokens, kubeconfig contents, private hostnames, and copied identifiers. For vulnerabilities, follow the [security policy](https://github.com/Timpan4/kubecove/security/policy).
