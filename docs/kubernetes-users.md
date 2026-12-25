# Per-user Kubernetes access

With per-user access, each person who signs in to `kubecove-server` acts in Kubernetes as themselves. Your existing RoleBindings decide what they can see and change. KubeCove has no permission system of its own. [ADR 0056](decisions/0056-kubernetes-native-users-and-access.md) records the design.

Use the [Helm chart](../deploy/helm/kubecove). It installs the server, its RBAC, the `users.kubecove.io`, `workspaces.kubecove.io` and `clusters.kubecove.io` custom resources and the admission policies.

## Choose a mode

| `kubernetesAccess.mode` | Who Kubernetes sees | Use it when |
| --- | --- | --- |
| `impersonation` (default) | The signed-in person, through [user impersonation](https://kubernetes.io/docs/reference/access-authn-authz/user-impersonation/) | The API server does not trust your identity provider. Works on every supported cluster. |
| `forwardToken` | The signed-in person, from their own ID token | The API server accepts tokens from the same OIDC issuer. KubeCove's own account then has no way to act as anyone. |
| `shared` | KubeCove's ServiceAccount, for everyone | One person, or a group that should all have the same access |

Cloudflare Access sign-in and startup tokens always use the shared account.

## Install

You need Kubernetes 1.30 or later, an OIDC application with the redirect URI `https://<host>/api/v1/oidc/callback`, and a `kubernetes.io/tls` Secret. KubeCove terminates TLS itself. A proxy in front must connect over HTTPS and keep the Host header.

```yaml
# values.yaml
image:
  tag: "<version>" # a release after 0.18.1
publicOrigin: https://kubecove.example.com
tls:
  secretName: kubecove-tls
oidc:
  issuer: https://id.example.com/
  clientId: kubecove
  clientSecret:
    name: kubecove-oidc
  scopes: "profile groups"
```

```sh
kubectl create namespace kubecove
helm install kubecove deploy/helm/kubecove --namespace kubecove --values values.yaml
```

The chart is installed from this repository. It is not published to a chart registry yet.

Then bind a group from your provider to a role, as you would for `kubectl`:

```sh
kubectl create clusterrolebinding developers-view --clusterrole=view --group=developers
```

People in `developers` now see what `view` allows. Settings → Account shows each person the username and groups Kubernetes sees, and which groups KubeCove ignored.

### Groups and usernames

- `oidc.groupsClaim` names the ID token claim with the groups. The default is `groups`. Most providers need an extra scope or a claim mapping.
- `oidc.groupsPrefix` is added to every group. Use it when names from your provider could match groups you use for something else.
- KubeCove ignores groups that start with `system:` or `kubecove:`, are not printable ASCII, or have outer spaces. It never trims or changes a name.
- `users.defaultGroup` gives everyone who can sign in one group. Without it, a person with no usable group and no username gets no access.
- A person without a username acts as `kubecove:user`. Never bind a role to that name, because many people share it. The `kubecove.io/subject` audit field tells them apart.
- `oidc.usernameClaim` takes the Kubernetes username from a claim. Use only a claim that your provider's admins control and that never changes. Anyone who can edit it can become any other user.

KubeCove learns about group changes from the provider, by renewing sign-ins in the background. A session ends when a renewal states other groups, and it reopens with the new ones.

- With `impersonation`, a session also ends once groups have not been confirmed for `users.maxGroupStaleness`, 15 minutes by default.
- With `forwardToken`, a renewal happens shortly before the ID token expires. Groups are therefore as old as your provider's ID token lifetime allows, because Kubernetes accepts the token until then.
- Without a refresh token, KubeCove cannot confirm groups again. The sign-in ends with the ID token. Some providers need the `offline_access` scope to issue a refresh token.

With either per-user mode, a sign-in never lasts longer than 12 hours.

## Manage users

KubeCove stores one `User` object per person in its own namespace:

```yaml
apiVersion: kubecove.io/v1alpha1
kind: User
metadata:
  name: u-6dad79fe775e363fde77c741e01a6e4f
  namespace: kubecove
spec:
  issuer: https://id.example.com/
  subject: 6f1c0b7e
  kubernetesUsername: anna   # optional: reuse Anna's personal RoleBindings
  groups:                    # optional: extra groups, always kubecove:*
    - kubecove:viewers
  blocked: false
```

`kubernetesUsername` and `groups` apply only with `impersonation`. With `forwardToken` the object is used for blocking and signing out.

By default the object is created at first sign-in, with only the issuer and subject. Set `autoCreateUsers: false` to require an admin to create it first. The person then sees a waiting screen with the name, issuer and subject to send you.

Manage users with `kubectl`, GitOps, or Settings → Account → Users. The page uses your own Kubernetes permissions, so you need `list`, `create` and `patch` on `users.kubecove.io` in KubeCove's namespace.

| Task | Change |
| --- | --- |
| Block a person | `blocked: true`. Their sessions, streams, terminals and port forwards end at once. |
| End every sign-in made so far | Set `signInsNotBefore` to the current time. A future time also refuses new sign-ins until then. |
| Remove a person | Block them. Deleting the object ends their sessions and deletes their saved workspaces, but with `autoCreateUsers: true` they get a new one at the next sign-in. |

Ending a terminal cuts its input and output. Kubernetes has no way to stop a process started through one, so a command the person already started may keep running in the container. Restart the Pod to be sure.

Anyone can end their own sessions on all devices with **Sign out everywhere**. It needs no Kubernetes permission.

### Write access to users is privileged

Whoever sets `kubernetesUsername` or `groups` decides what a person can do in the cluster. Kubernetes RBAC does not check that by itself. The chart installs a `ValidatingAdmissionPolicy` that lets you add only usernames and groups that you may `impersonate`. For example, this lets support staff hand out one group:

```yaml
rules:
  - apiGroups: [kubecove.io]
    resources: [users]
    verbs: [get, list, watch, create, patch]
  - apiGroups: [""]
    resources: [groups]
    resourceNames: ["kubecove:viewers"]
    verbs: [impersonate]
```

A GitOps controller that applies `User` objects needs the same permission. Do not aggregate `users.kubecove.io` into the built-in `admin` or `edit` roles. A second policy stops KubeCove's own ServiceAccount from writing anything except the issuer and subject.

### Object names

The name is `u-` and the first 32 hexadecimal characters of a SHA-256 hash. The hash input is the issuer's length in bytes as an 8-byte big-endian number, the issuer, the subject's length in the same form, and the subject. KubeCove ignores objects with any other name.

```python
import hashlib

def user_name(issuer, subject):
    parts = (value.encode() for value in (issuer, subject))
    data = b"".join(len(part).to_bytes(8, "big") + part for part in parts)
    return "u-" + hashlib.sha256(data).hexdigest()[:32]

assert user_name("https://id.example.com/", "6f1c0b7e") == "u-6dad79fe775e363fde77c741e01a6e4f"
```

## Serve several clusters

With `impersonation`, one KubeCove server can serve other clusters too. People choose them where they choose a cluster today, and each cluster's own RoleBindings decide what they can do there. KubeCove must reach the other cluster's API server.

1. In the other cluster, install only the account that KubeCove needs. Set the [`impersonation` and `capabilities`](#limit-who-kubecove-can-act-as) options as for the KubeCove server. The account must accept every user and group that the server allows, and `readOnly` if the server uses it. If a group or `readOnly` is missing, the cluster is not available. If only a username is missing, that person gets `403` there.

   ```sh
   helm install kubecove deploy/helm/kubecove --namespace kubecove --create-namespace --set remoteCluster=true
   ```

2. Copy its token into a Secret next to the KubeCove server. The `kubecove-token` Secret in the other cluster holds the token and `ca.crt`.

   ```sh
   kubectl --context prod --namespace kubecove get secret kubecove-token --output jsonpath='{.data.token}' | base64 --decode > token
   kubectl --context ops --namespace kubecove create secret generic prod-credentials --from-file=token
   rm token
   ```

3. Allow KubeCove to read that Secret, in the values of the KubeCove server:

   ```yaml
   registeredClusters:
     credentialSecrets: [prod-credentials]
   ```

4. Register the cluster next to the KubeCove server:

   ```yaml
   apiVersion: kubecove.io/v1alpha1
   kind: Cluster
   metadata:
     name: prod # the name people see
     namespace: kubecove
   spec:
     server: https://prod.example.com:6443
     certificateAuthority: |
       -----BEGIN CERTIFICATE-----
       ...
     credentialsSecret: prod-credentials
   ```

The cluster appears within 30 seconds. KubeCove first checks that the credential can impersonate and cannot read workloads itself. If the check fails, the cluster stays in the list and says why.

- Usernames and groups from your sign-in provider count in every cluster. `kubernetesUsername`, `groups` and `users.defaultGroup` are assigned in KubeCove and count in a registered cluster only with `useAssignedIdentity: true` in its `spec`. Whoever may edit `User` objects then also decides about access there.
- A Secret can hold a client certificate in `tls.crt` and `tls.key` instead of a `token`. KubeCove does not use kubeconfig files, credential plugins or insecure TLS for registered clusters.
- To replace a credential, change the Secret. Sessions stay open.
- Changing or deleting a `Cluster` ends the sessions that used it, usually within 30 seconds and at most about 80 with up to 64 clusters. To stop new requests at once, delete the ServiceAccount in the other cluster. Open terminals and forwards end when the `Cluster` is deleted, or within ten minutes at the next check.
- To create or change a `Cluster`, you must be allowed to read the Secret it names. KubeCove sends that credential to the URL in the `Cluster`.
- Settings → Account and the Users page describe the cluster that KubeCove runs in.

## Saved workspaces

With either per-user mode, a person's saved workspaces follow them to every browser and desktop app that they sign in from. KubeCove stores each one as a `workspaces.kubecove.io` object in its own namespace, owned by the person's `User`. Back up both resources together. A restored `User` has another UID, so Kubernetes deletes its restored workspaces unless you update their owner references.

- Two devices can change the same workspace. KubeCove merges changes to different parts. If both changed the same part, the first saved change stays and the other device shows a notice.
- Workspaces hold names, port-forward targets and RBAC review notes. They hold no resource contents or credentials.
- KubeCove's own account writes them, and people need no permission. Whoever can read `workspaces.kubecove.io` directly sees everyone's workspaces, so do not aggregate it into `view`, `edit` or `admin`.
- A person can have 100 workspaces of at most 64 KiB each.
- Settings stay in each browser or desktop app.

Workspaces that were saved in a browser before stay there. The workspace page offers **Copy to my account**. In the desktop app, export them and import them after signing in.

## What a stolen KubeCove pod can do

KubeCove's code never impersonates `system:` users or groups. Someone who takes over the pod or its token can skip that code. Kubernetes RBAC is then the only limit:

| Setup | What the attacker gets |
| --- | --- |
| `impersonation`, default | Effectively cluster-admin. The account may impersonate any user and group. |
| `impersonation` with an allowlist | Whatever the listed groups and usernames can do |
| `impersonation` with an allowlist and `readOnly` | Reads by the listed groups and usernames, without Secrets, exec or proxies |
| `forwardToken` | The tokens held in memory, for as long as your provider renews them. The account itself reaches only `users.kubecove.io` and `workspaces.kubecove.io`. |
| `shared` | Whatever `sharedClusterRole` allows |

In both per-user modes the attacker can also read and change everyone's saved workspaces. With [registered clusters](#serve-several-clusters), the attacker also gets every credential in `registeredClusters.credentialSecrets`, and can act in those clusters as anyone that credential may impersonate.

The default matches `kubectl` and needs no list to maintain. If the pod's exposure worries you, use `forwardToken` where the API server supports it, or the options below.

### Limit who KubeCove can act as

```yaml
impersonation:
  allowedGroups: [developers, "kubecove:viewers"]
  allowedUsers: [anna]
```

Setting either list restricts both. KubeCove leaves out groups that are not listed and shows them under Settings → Account. A person whose username is not listed gets no access. `kubecove:user` is always allowed.

### Read-only mode

`capabilities.readOnly: true` caps everyone to reads, including cluster admins. Kubernetes enforces it through [constrained impersonation](https://kubernetes.io/docs/reference/access-authn-authz/user-impersonation/), which needs Kubernetes 1.36 or later with the `ConstrainedImpersonation` feature gate on. The chart refuses older versions. There, list only groups that have read access in `impersonation.allowedGroups`.

| Exception | What it allows |
| --- | --- |
| `capabilities.secrets` | Reading Secrets. Helm keeps releases in Secrets, so Helm views are empty without it. |
| `capabilities.exec` | Terminals and port forwards |
| `capabilities.writes.namespaces` | Changes in the listed namespaces. KubeCove's own namespace is refused. |
| `capabilities.userManagement` | Changes on the Users page |
| `capabilities.extraReadApiGroups` | Reading more custom resources. The chart lists the built-in, Argo CD, Flux, cert-manager, Cilium and KEDA groups. |

The cap ends if KubeCove's account also holds the plain `impersonate` verb or a `*` verb through any other binding. The server checks this at startup and every ten minutes, and stops serving users when it finds one. The check covers cluster-wide grants, KubeCove's own namespace and `default`. Look for RoleBindings to KubeCove's ServiceAccount in other namespaces yourself:

```sh
kubectl get rolebindings -A -o wide | grep kubecove/kubecove
```

## Move from the example manifest

[`deploy/kubernetes/kubecove.yaml`](../deploy/kubernetes/kubecove.yaml) binds KubeCove's ServiceAccount to `view`. With per-user access that account must not read workloads, and the server refuses to start while that binding exists.

1. Set up the OIDC application, the TLS Secret and `values.yaml` as above. To keep the data volume, set `persistence.existingClaim: kubecove-data`.
2. Remove the old workload and its permissions. The PersistentVolumeClaim and namespace stay.

   ```sh
   kubectl -n kubecove delete deployment/kubecove configmap/kubecove-kubeconfig serviceaccount/kubecove
   kubectl delete clusterrolebinding kubecove-view
   ```

   Also delete any other binding you gave that ServiceAccount, such as `cluster-admin`.
3. Install the chart.
4. Bind your provider's groups to roles before people sign in. Someone who relied on the shared account has only their own permissions now.

Saved workspaces in each person's browser or desktop app are not affected. After signing in, people can [copy them to their account](#saved-workspaces). Connected Argo CD sign-ins on the server are kept per person.

## When access fails

| Message | Cause and fix |
| --- | --- |
| No cluster access yet | The token had no usable group. Compare `oidc.groupsClaim` and `oidc.scopes` with your provider, or assign the user a group. |
| Your KubeCove user hasn't been created yet | `autoCreateUsers` is off. Create the `User` object with the values shown. |
| No visible access | Sign-in worked, but no role is bound to the person's username or groups. |
| KubeCove cannot check your access | The server cannot read `User` objects, or its self-check failed. The server log names the permission. |
| `can list pods` at startup | The ServiceAccount still has a workload binding. Remove it. |
| `--mcp cannot be combined with --kubernetes-impersonation` | MCP requests carry no person's identity, so the server refuses the combination. |
| `The cluster <name> is not available` | A [registered cluster](#serve-several-clusters) failed its check. The message names the reason, and the server log has a `cluster_unavailable` event. |
| `uses only the username and groups from your sign-in provider` | The person's access was assigned in KubeCove, and that cluster does not use it. Map a group in your provider, or set `useAssignedIdentity`. |
