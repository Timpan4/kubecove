# ADR 0054: GitOps administration

## Status

Accepted on 2026-12-24 under the owner's delegation for roadmap Waves 2 and 3.

This record holds two decisions. Each can be withdrawn without the other:

1. A read-only inventory of Argo CD and Flux administration, and the failures that objects share.
2. Reviewed changes to Argo CD repositories, destinations and projects.

## Context

One broken repository, cluster or controller makes many Applications, Kustomizations and HelmReleases fail at once. KubeCove showed each failure on its own, so the user had to find the common cause. The objects that explain it are administrative: Argo CD keeps repositories and clusters in Secrets next to their credentials, and its sign-in settings in ConfigMaps that can hold secrets by mistake.

Reading an Application is a common permission. Reading those Secrets is not.

Alternatives considered:

- **The Argo CD API.** It hides credentials and knows live connection state. It needs a second sign-in, which stays opt-in under [ADR 0013](0013-argocd-connected-inspection-and-operations.md), and does not cover Flux.
- **Only what Applications report.** It needs no Secret, but cannot show an unused, removed or externally managed registration. KubeCove uses it for shared failures and connection health.
- **The registration Secrets, a few fields only.** Chosen for the inventory.

## Decision 1: read-only inventory and shared failures

### Shared failures

Every user may see shared failures. The read uses the user's own permissions and names only objects that the user can read or that such an object names. When a list is denied or fails, the answer says that more consumers may exist and gives no invented number.

- An Argo CD failure joins a repository, destination or repo-server group only when its text holds a phrase Argo CD writes for that case. With several repositories and none named, it stays with the Application.
- A Flux failure joins a source group when the source object reports it, or when the consumer reports an unusable source that KubeCove could not read. It also follows `spec.dependsOn`.
- A controller group needs a component without a ready replica, or gRPC reports that the repo-server did not answer. Its objects are shown as waiting unless they report the failure themselves.
- Any other failure stays independent, also while a group holds the same object.

### Access to the inventory

| Provider | Required permission |
| --- | --- |
| Argo CD | `list secrets` in the namespace of that instance |
| Flux | `list deployments.apps` in the Flux namespace, and `list kustomizations` in all namespaces |

Rust asks Kubernetes with a SelfSubjectAccessReview for each instance. Without a clear yes the inventory holds only the reason: no row, name, count or action. `list secrets` is the right gate for Argo CD because it already gives access to every credential of that instance.

### What Rust may read

| Object | Read | Never returned |
| --- | --- | --- |
| Secrets labelled `argocd.argoproj.io/secret-type` as `repository`, `repo-creds` or `cluster` | `name`, `url`, `type` and `server`, the object's name, UID and labels, and its owner references | Any other key, annotations, or whether a credential is set |
| `argocd-cm`, `argocd-rbac-cm` | Whether OIDC is set, Dex connector types, whether the admin account is on, the default role | Issuers, client IDs, connector settings |
| `argocd-notifications-cm` | The names of services and triggers, the number of templates | Values |
| AppProjects | Specification, and the number of issued tokens | Token IDs |

Kubernetes cannot return part of a Secret, so the API server's answer passes through Rust memory. Rust parses only the listed fields and drops the answer. It does not use the `kube` client's own parser there, because that logs the whole answer when parsing fails. Addresses lose their user, password, query and fragment.

Connection health comes from what Applications report. KubeCove does not connect to a repository or cluster. The inventory is not stored, and the MCP server does not offer it.

### Flux tenants

For each namespace the inventory says whose permissions its Kustomizations, HelmReleases and ResourceSets apply with: service accounts of that namespace, the controller, or not known. It names the accounts and says that their permissions were not checked. It never calls a tenant isolated, because an account of its own can still be bound to `cluster-admin`. Checking that needs every role and binding, which this read does not ask for.

A ResourceSet without a service account counts as not known. It applies with the permissions of Flux Operator or with the operator's default account, and KubeCove does not read that setting.

## Decision 2: administrative writes

Nine changes: register, rotate and remove a repository or destination, and create, edit and remove a project. Each is a Plan of kind `GitOpsAdministration` under [ADR 0045](0045-multi-object-plans.md). It gets the Plan's permission check, dry run, one-time review and final check of UID and resourceVersion. The access rule above applies before each preview and again at confirmation.

### Credentials

KubeCove has no input for a credential and never stores one. The user names an existing Secret in the namespace of the Argo CD instance.

- The review holds the name, UID and resourceVersion of that Secret, and nothing from its data.
- Rust reads the value only inside the confirmed write, sends it once and drops it. A changed or replaced Secret stops the write before anything is sent.
- No preview, log, error, diagnostic or answer holds a value. The preview says that Secret values are not shown.

A credential field in the client was refused. It would be simpler for the user, but the value would cross the client, the transport and a pending review.

### Rules for each change

- A URL with a user, password or query is refused. The user of an `ssh` address is allowed, because it is a login and not a secret.
- The inventory shows the repositories of a project without users, passwords and queries. An entry that comes back as it was shown keeps its live value, and the review says that KubeCove hides a part. When two entries look the same and only one comes back, the edit is refused.
- A project edit names the resourceVersion that its form started from. Another version is refused, because the edit replaces whole lists.
- A rotation is refused for an `http` address, as a registration with a credential is.
- A registration without a credential names the credential template that Argo CD uses for the address, if there is one.
- The review of a credential says that the dry run did not include it.
- A removal and a rotation name everything readable that uses the object, and say when more may exist. They compare addresses as Argo CD does, so `git@host:path` and `ssh://git@host/path` are one repository, and they read the sources of a hydrator. When something could not be read, the review never says that nothing uses the object.
- Registering or removing a destination names each ApplicationSet whose cluster generator selects it. KubeCove does not preview the Applications that it then generates or deletes. A removal says that the deployed objects keep running only when no such generator exists and every ApplicationSet was read.
- When another controller owns the object, the review names it and blocks the change, because that controller would undo it.
- Only a user who passes the access rule sees an action. Access to Applications never gives one.

Other Plans refuse every Secret. ADR 0045 makes two exceptions for this record. A sealed write registers a repository or destination or rotates its credential. A deletion removes one, only while the Secret still has its Argo CD label. The dry run of a sealed write has no credential, so an admission rule that checks the credential can still refuse the confirmed write.

Flux has no write here. KubeCove prepares files for the repository that owns the installation, and applies none of them.

## Consequences

- A user with only Application access still learns which cause their failures share, and sees nothing administrative.
- An administrator with narrower rights than `list secrets` sees no inventory. This is safer than a partial one that looks complete.
- Argo CD can change its error texts. An unknown text then shows as an independent failure, not in a wrong group.
- One cluster that Applications name both by server and by name can show as two destination groups, because only the registration Secret links the two.
- An Application outside every instance's namespace, on an Argo CD older than 2.11, counts as a user of each instance, because nothing in it names its own.
- An outage of some shards of a controller forms no group. The controller panel shows it.
- The two parts are in separate modules (`admin/argo` and `admin/writes`), so the writes can be removed alone.

## Not covered

- Live connection tests, controller queues and sign-in state from the Argo CD API.
- Access to repositories or clusters that KubeCove would contact itself.
- Changes to sign-in, notifications, RBAC or Flux installations.
