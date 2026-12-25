# ADR 0050: Helm release management

## Status

Accepted on 2026-12-24 under the owner's delegation for roadmap Waves 2 and 3.

## Context

KubeCove shows Helm releases and can ask Flux to reconcile one. It cannot install, upgrade, roll back or uninstall a release. Those operations change many objects, run the chart's hooks and write a release record that other Helm clients read. They need a review that shows what will happen, and Helm's own behavior.

Rendering is the hard part. A chart that renders differently from Helm, even in one field, is a wrong upgrade. The choices were:

| Choice | Result |
| --- | --- |
| A Rust engine | No crate implements Helm's engine. The ones found cover Go's `text/template` only, or start the `helm` program |
| The official `helm` program | `helm template` always renders revision 1 and gives `lookup` an empty answer. Cilium and Grafana would then get new certificates and passwords at every upgrade. `helm upgrade --dry-run` needs a cluster and its credentials |
| The Helm SDK in WebAssembly | The same code in a stronger sandbox, for a large new runtime dependency |
| A small program on the Helm SDK | Helm's own code, with KubeCove in control of every read and write |

## Decision

### The engine renders and does nothing else

`tools/helm-engine` is a small Go program that links the official Helm SDK v4.3.3. KubeCove starts it for one request, writes JSON to its input and reads JSON from its output. It inspects a chart, renders it, reads a manifest with Helm's YAML rules, and computes Helm's three-way patch.

It gets no arguments, environment, file, kubeconfig or address, and it never opens a connection. The Kubernetes libraries it links do contain network code, which it does not call. KubeCove stops it after 30 seconds and limits its output to 64 MiB. It also stops when the request is cancelled or the session ends. This is separation, not a sandbox: the process runs as the KubeCove user.

At most two engine processes work at once for the whole server, and one for each session. Another request waits up to 30 seconds and then fails with a message to try again. Each process has a soft memory limit of 512 MiB. At 1 GiB it dies, on Linux through a resource limit and on Windows through a job object. macOS has no such limit that it is documented to enforce, so only the soft limit applies there. This limit also stops YAML whose aliases repeat a large text. The YAML libraries limit how many aliases a document expands, but not how large the result is.

- `lookup` returns to KubeCove as a question. KubeCove reads the object with the user's own permissions and renders again. A denied read stops the review, because an empty answer would generate new secrets over stored ones. All answers of one review together have at most 16 MiB. The review lists each object that was read.
- The rendered result is kept with the review and applied as it is. It is never rendered again, because templates can use random functions.
- A remote reference in a values schema is refused. Chart dependencies are never downloaded.
- KubeCove looks for the program beside itself or at `KUBECOVE_HELM_ENGINE`, never on `PATH`. A protocol number stops a program from another version.
- Without the program KubeCove starts normally, and only an uninstall is available. A rollback needs it to read the stored manifest as Helm does.

### KubeCove owns the release

Rust reads and writes the release record, checks permissions, applies the objects and runs the hooks. A client sends a release, an operation, a chart digest and values. It gets a review ID, and confirming sends only that ID.

A review binds the context and connection, the release record and its revision, the chart digest, a digest of the values, and the identity and version of each object. KubeCove checks these and the permissions again before the first write. If anything differs, nothing is written. A review works once.

The review shows separately:

- the change of each user-supplied value, and whether the values match the chart's schema;
- the change of each object;
- hooks and CRDs, whose effect the object changes cannot predict;
- the cluster reads of the templates;
- the Argo CD or Flux object that manages the release, that it can overwrite a direct change, and where a lasting change belongs.

A run reports each object, hook and CRD, and the release record. It is not atomic. A failed or stopped run is recorded as failed and is not rolled back by itself. A write whose answer is lost is shown as unconfirmed, ends the run and is not sent again. "Kubernetes accepted every change" does not claim that a workload is healthy.

As in Helm, an install creates missing CRDs of the `crds` directory, and no operation changes or deletes them. `helm.sh/resource-policy: keep` is honored. Helm also creates any other object that it finds in that directory, and no uninstall deletes it. KubeCove refuses to install or upgrade such a chart and names the objects. It checks the kind again before each write.

Helm deletes whatever has the name of a hook before it creates the hook. KubeCove deletes only an object from the reviewed release, with the UID from the review, or one that the same run created. Helm puts no marks of its own on a hook, so one of these has to show where the object is from:

- Helm's release annotations and its `managed-by` label;
- a `helm.sh/hook` annotation in the release's namespace, together with the labels `app.kubernetes.io/instance` and `app.kubernetes.io/managed-by`, or the older `release` and `heritage`;
- a `helm.sh/hook` annotation on an object in the release's namespace or without a namespace, when a stored revision of this release lists a hook with the same API group, kind, namespace and name. A label or annotation that names another release rules this out.

Otherwise the review is blocked and names the object. A chart without labels on its hooks still upgrades, because the record of its last revision lists them. The cost is a hook whose object is left over when no stored revision lists it, such as after its history was removed. The user then deletes that object or skips the hooks. A hook object without a namespace and without labels can also belong to a release of another namespace whose chart uses the same name, and the record cannot tell the two apart. The review names the object before anything is deleted. The review says for each hook which object it deletes first and when the new one is deleted.

### Unfinished releases

A client that stops during an operation leaves its revision as `pending-install`, `pending-upgrade` or `pending-rollback`. An uninstall is always possible. A rollback is possible when all of these hold:

- no operation of this KubeCove session works on the release;
- Kubernetes stored the record longer ago than the longest operation can take. That is one hour, plus ten minutes for each run of a hook in the record;
- the review names the unfinished revision and says that another Helm client can still be working on it.

The rollback is bound to the UID and `resourceVersion` of every record like any other operation, so a client that is still writing records stops it. KubeCove cannot see a client that only changes objects, which is why the user has to know. The unfinished revision keeps its status in the history, as in Helm. An upgrade stays blocked, because there is no finished revision to compare it with.

### One reader for release records

The release list, the details and the operations decode a record in the same way. A record whose name, namespace or revision differs from its storage object is unreadable for all of them, because an operation could otherwise change another release than the one shown.

### Sensitive values stay in Rust

A value is withheld when its key names a credential, when it looks like one, or when it is part of a stored, rendered or looked-up Secret. The same rule covers objects, engine messages and notices, also when a message escapes or cuts the value. After a template has read a Secret, KubeCove withholds the engine's reason for a failure completely, because a template can change the value before it puts it in the message. Some harmless values are withheld too. A chart that copies a credential in an encoded form into another object can still show that form. The digest of the values uses a key of the session, because a plain hash of a short password can be guessed.

### Chart sources

The user approves each `https://` repository or `oci://` registry, or picks a chart file. KubeCove fetches only when the user asks, from an approved address. Credentials go only to that address and are never returned. The archive's SHA-256 names the chart from the review to the run, and it is compared with the digest that the source publishes.

Approved sources, their credentials and the charts live in the session's memory and are gone when it ends. This version does not store approved sources between sessions. A later version may store only the name and address of a source.

On a server, loopback, link-local and private addresses are always refused, and no setting changes that. Internal repositories and registries work only in the desktop app. An allowlist for servers can be added later with its own review.

### What stays out

KubeCove does not run post-renderers or Helm plugins, because both start other programs. It has no automatic rollback, because that hides a failed state behind more writes. The user can review a rollback instead.

### Building and shipping the engine

The program ships where kubeconform ships: desktop bundles, server archives, the container and the Nix packages. It adds 35 to 39 MB unpacked and 10.5 to 12.4 MB under gzip for each platform.

The binaries are not committed. `go.sum` pins the modules, `go.mod` pins the toolchain, and the build is reproducible: no C compiler, no build paths and no build ID. `rust/bin/helm-engine.sha256` holds the digest of each target, and the release and container builds refuse another one. A pull request that changes the helper runs its tests and rebuilds every target against the digests. Nix builds the same source with its own Go and pins the modules by hash. `helm-engine licenses` prints the licenses of everything it links.

## Consequences

- The repository has a Go program, and building a release needs Go. Other development does not.
- A Helm update means new module versions, new digests, a new Nix hash and a new comparison with the official program. Helm security fixes need a KubeCove release.
- Rendering agrees with Helm 4.3.3. Another Helm client can still write the same release, which the revision check detects.
- The user approves chart sources again in each session.
