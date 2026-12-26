# ADR 0049: Container file transfer

## Status

Accepted on 2026-12-24 under the owner's delegation for roadmap Waves 2 and 3.

## Context

`kubectl cp` copies files through `tar` in the container. It runs without a review, and it unpacks an archive that the container controls on the user's computer. That unpacking has been the source of several path traversal vulnerabilities in kubectl.

Kubernetes has no file API. Every copy runs a program in the container and needs the `pods/exec` permission, which also allows any other command. [ADR 0005](0005-guarded-pod-exec-sessions.md) already covers interactive exec with a confirmed command. File transfer needs its own rules because KubeCove chooses the commands and the bytes leave the cluster.

## Decision

### Choices

- **Uploads** are allowed, with the review below.
- **Secret values** are never downloaded. KubeCove refuses and does not only warn. That `pods/exec` could print them does not change the rule that no Secret value reaches a client, a log or an export.
- **Node files** behind a `hostPath` volume are never downloaded either. They can include the node's `/proc` and the kubelet's copies of Secrets of every Pod on that node.
- **Limits** are 512 MiB per copy, 2,000 listed entries and four running copies per session.

### Scope

- Browse one directory at a time.
- Download one regular file, or one directory as an uncompressed tar archive. KubeCove never unpacks it.
- Upload one regular file.
- Symbolic links are shown and never followed as a source or target. Devices, sockets and pipes are refused.

There is no recursive upload, delete, rename, edit or copy between containers. MCP gets none of these commands.

### Commands in the container

Rust starts fixed programs with separate arguments: `find`, `stat`, `ls`, `readlink`, `cat`, `sha256sum`, `tar`, `mv` and `rm`. No shell runs. A path must be absolute and without `..` or control characters. It is one argument after `--`, or it starts with `/` where a tool has no `--`.

A container without a needed program gets a plain refusal that points to a debug container. KubeCove does not install a helper.

### Target

Context, namespace, Pod name, Pod UID, container and the container's current run are bound by the review. Rust reads the Pod again before every command and refuses another UID or run. Exec addresses a Pod by name, so a Pod that is replaced between that read and the exec request can still receive the command. Kubernetes offers no precondition that closes this gap.

### Review

A client sends a request and gets a review. It then returns only the review ID, which works once, for five minutes, in the same session. Before the copy, Rust also compares the kubeconfig source and the connection with the reviewed ones.

An upload review shows the target path, the local file's size and SHA-256, the file it replaces and how long the new file lasts on that volume. For a `hostPath` volume it says that the file is written to the node. A file that exists needs a second review with explicit consent. Read-only volumes and read-only root file systems are refused.

### Refused uploads

The review refuses an upload below `/proc`, `/sys` or `/dev`, also through a link, and Rust checks this again right before the copy and before the final `mv`. Below `/proc/<pid>/root` the file would land in another container, or on the node with `hostPID`. The review could then not say which volume it is on or how long it lasts. An upload is also refused when Rust cannot tell where one of the container's volumes is mounted.

### Refused downloads

The review refuses these, and Rust checks them again right before the copy, on the desktop and for the server route:

- A path at or below the mount of a Secret volume, a projected Secret, a service account token, the private key of a `podCertificate` or a `hostPath` volume.
- A directory above such a mount. The refusal names the mounts. KubeCove does not filter the archive.
- `/`, because it holds `/proc`.
- Everything below `/proc`, such as `environ`, except `/proc/<pid>/root/<path>`. That form reaches the application's files from a debug container. `<path>` is checked against the Secret and `hostPath` mounts of every container in the Pod.
- `/proc/<pid>/root/<path>` too when the Pod sets `hostPID`, because the process can be one of the node with the node's files.
- Everything below `/sys` and `/dev`.
- A path that the container cannot resolve.
- Any path when Rust cannot tell where such a volume is mounted. The container's user may not be able to read the mount path, or the path has a `..` after a link.

Rust resolves the path one link at a time with `stat` and `readlink` in the container, and compares the result. Mount paths are resolved too, because an image can link `/var/run` to `/run`. Kubernetes accepts `.`, `..` and a relative path in `mountPath`, so Rust removes those first. A mount below `/proc`, `/sys` or `/dev` is left out, because nothing there can be copied. `readlink -f` is not used: it reads `/proc/<pid>/root` as a link to `/` and so names a file in the wrong container.

Listing the names in a Secret mount is allowed. Names are not values.

The check knows a Secret and the node's files by the volumes in the Pod. It does not recognize:

- a copy that a program wrote elsewhere, such as a rendered configuration file
- values that a CSI driver or an init container fetched into another kind of volume
- the node's files behind a PersistentVolumeClaim whose volume is a `hostPath` or `local` one
- a link that a program in the container swaps between the check and the copy

### Download

1. Rust checks that the path is still the reviewed kind and not a refused one. A file may have grown, as logs do.
2. `cat` or `tar` streams the bytes. The copy stops at the limit, on a cancel and after two minutes without data.
3. `sha256sum` in the container is compared with the received bytes. A mismatch fails the copy unless the file changed meanwhile.

The desktop writes to a new private file next to the picked destination and renames it at the end. It refuses a destination that is a link or not a regular file. A copy that fails, is cancelled or is dropped removes the new file.

An archive has no checksum in the container. Its headers are checked while they pass. A cut or damaged archive fails. Entries with an absolute path, a `..` part or a link that leaves the directory add a warning, because the user will unpack the archive with another tool. So does an entry whose extended header replaces its size, because another tool can then find entries that this check does not see.

A cancel is refused once the complete copy is being saved.

`cat`, `tar`, `ls` and the other commands without input do not end with their connection. The container runtime keeps the pipe open, and a command that still has output waits until the container restarts. So after a cancel or a failure, Rust reads the rest and drops it, for at most two minutes and 512 MiB. A larger directory or a slower connection can leave one waiting command in the container.

### Upload

1. Rust checks that the target is still as reviewed: the same size, mode and modification time, or still absent.
2. The bytes go through `tar` into a new file with a random name in the same directory. The archive holds one header that KubeCove writes. It is completed only when the bytes match the reviewed size and SHA-256.
3. Rust checks the new file's size and, where `sha256sum` exists, its digest. It checks the target again.
4. One `mv` puts the file in place. Without consent to replace, that is `mv -n`.

The new file keeps the old file's mode, not its owner or extended attributes. A failure or cancel before step 4 removes the new file. When that is not possible, the result says that a partial file can be left.

A lost answer to step 4 gives the result `unconfirmed`. KubeCove never sends the upload again. A copy uses a client that sends each request once, because the usual one repeats an exec after a 429, 503 or 504. A cancel is refused from step 4 on.

A write between the last check and `mv` is not detected when the user agreed to replace the file.

### Verification wording

`Verified` means that the container computed the same SHA-256 as KubeCove. A compromised container can report any digest. Without the tool, the result says that the copy is not verified and whether the size matches.

### Server

`POST /api/v1/container-files/{reviewId}/download` and `/upload` stream the bytes. They use the same sign-in, Host, Origin and session checks as every other route. The server keeps at most a few chunks in memory and writes no file. The 2 MiB request limit does not apply to the upload route. The reviewed size does.

A download that fails after its first byte breaks the response off, so a client cannot take it for a complete file. A desktop client also compares its own digest with the server's result before it saves the file.

A closed session, an expired sign-in or a client that goes away cancels the copy. On a server with sign-in, the person's credentials end together with the session. The removal of an upload's partial file can then be refused, and the file stays in the container.

### Data handling

File contents, paths and digests are not logged or cached. Metrics hold the route, its duration and its outcome. Results stay in memory for the session, for the last 20 copies.

## Consequences

- Browsing runs programs in the container, so it appears in the cluster's audit log as exec requests, several per directory.
- Distroless containers have none of these programs. They need a debug container, whose file system is not the application's. Its process namespace has to be shared to reach the files under `/proc/<pid>/root`. That works for downloads only, so KubeCove has no way to upload into a distroless container. A file can still go to a volume that a container with these programs mounts too.
- A directory such as `/etc` or `/run` cannot be downloaded whole when a Secret, token or `hostPath` volume is mounted below it. Most Pods mount a service account token below `/run` or `/var/run`.
- Files on a `hostPath` volume, such as the logs a node agent reads, need another tool.
- A file larger than 512 MiB needs `kubectl cp` or object storage.
- A change to a container's own file system is lost on restart. The review says so and names the image or its source as the durable place.

## Validation

Unit tests run the copy against a scripted container. They cover paths, forged listing rows, links, hostile and cut archives, the limit, a cancel, a disconnect, a command that still writes after a stop, missing programs, checksum mismatches, a changed target, a lost final answer and a replaced Pod. One test answers the final `mv` over HTTP with a 504 and expects a single request. For Secrets and `hostPath` volumes they cover linked parents, parent directories, `/proc`, mounts of another container, and a link or mount that appears after the review. They do not prove behavior of GNU, BusyBox or toybox programs. Before acceptance, run a download, a replacing upload and a cancel in the Kind lab against a Debian and an Alpine image.
