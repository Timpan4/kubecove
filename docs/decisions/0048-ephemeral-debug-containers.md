# ADR 0048: Reviewed ephemeral debug containers

## Status

Accepted on 2026-12-24 under the owner's delegation for roadmap Waves 2 and 3.

It works under [ADR 0003](0003-guarded-live-sessions.md), [ADR 0004](0004-guarded-cluster-operations.md) and [ADR 0005](0005-guarded-pod-exec-sessions.md), and needs its own decision because it combines a lasting change to a Pod with an interactive session.

## Context

Pod exec needs a running container with a shell. Distroless images have none, and a crash-looping container does not stay up. `kubectl debug` solves this by adding an [ephemeral container](https://kubernetes.io/docs/concepts/workloads/pods/ephemeral-containers/) to the live Pod.

That is a different kind of change from an exec session:

- The container can never be removed or edited. It stays in the Pod spec until the Pod is deleted, and it never restarts.
- It runs an image that the Pod's author did not choose, inside the Pod's network.
- With `targetContainerName` it joins the process namespace of another container. Through `/proc` it may read that container's environment and files, including mounted Secrets.
- In a Pod with `hostPID`, `hostNetwork` or `hostIPC` it gets the processes, the network or the shared memory of the Node.
- It needs `patch` on `pods/ephemeralcontainers`, and a terminal needs `pods/attach`. Neither follows from `pods/exec`.

## Decision

### What can be added

KubeCove adds one container per review to one exact Pod. The client sends the Pod's identity, an image, a target container or none, a shell and a profile. Rust builds everything else, and no request carries a container spec, a patch, arguments, environment variables or volumes.

| Choice | Allowed |
| --- | --- |
| Image | `busybox:1.38.0`, `alpine:3.25.1` and `nicolaka/netshoot:v0.17` from Docker Hub, or a typed reference |
| Command | `/bin/sh` or `/bin/bash`, without arguments |
| Target | An app container or sidecar of the Pod, or none |
| Profile | General, Baseline or Restricted |

The kubelet pulls the image with the Pod's own pull settings. KubeCove contacts no registry. A typed reference must have the plain `host/path:tag@digest` form, so it cannot carry credentials. The review warns about an image outside the list and about one without a fixed version.

The profiles follow [`kubectl debug`](https://kubernetes.io/docs/tasks/debug/debug-application/debug-running-pod/#debugging-profiles):

| Profile | Security context |
| --- | --- |
| General | Adds `SYS_PTRACE` |
| Baseline | None of its own |
| Restricted | No privilege escalation, all capabilities dropped, `RuntimeDefault` seccomp, not root |

Restricted runs as the user that the target declares, or 65532 when it declares none or root. Only the same user can look into the target's processes.

There is no `netadmin` or `sysadmin` profile. `NET_ADMIN` can change the network of every container in the Pod, and `sysadmin` is privileged on the Node. Reading connections, DNS and HTTP needs neither.

### Which Pods

Rust refuses a mirror Pod, a finished Pod, a Pod that is being deleted, one without a Node and a Windows Pod. The container could not start there and would still stay in the spec.

A Pod with `hostPID`, `hostNetwork` or `hostIPC` is not refused, because such Pods, often Node agents, need debugging too. The review says it plainly, in its first sentence and as the first warnings:

- With `hostPID` the shell sees every process on the Node, also when a target container is named, because the kubelet then ignores the target. With enough rights, such as root with `SYS_PTRACE`, it can reach the Node's files.
- With `hostNetwork` it uses the Node's network.
- With `hostIPC` it shares the shared memory and message queues of the Node's processes.

Rust decides whose processes the shell sees, and both clients show that value.

### Review

The commands are `get_debug_container_state`, `preview_debug_container`, `execute_debug_container` and `get_debug_container_status`. Reviews use the shared store of [ADR 0024](0024-resource-actions-review.md) and [ADR 0037](0037-session-revocation-and-action-authorization.md) in their own instance: one pending review per session, five minutes, single use. Execution accepts only the review ID.

A preview:

1. Requires the UID of the Pod the user is looking at.
2. Binds the kubeconfig source and the resolved connection.
3. Checks `patch pods/ephemeralcontainers`, `create pods/attach` and `get pods/attach` for the exact Pod. Attach is part of it, because a container that nobody can attach to only leaves its mark. Kubernetes authorizes a WebSocket attach as `get`, and newer versions check `create` as well.
4. Sends the exact patch to the subresource as a server dry run, with the UID and resourceVersion as preconditions.

The review shows the context, Pod, container name, image, command, target, security context and permissions. It always states that the container stays in the Pod until the Pod is deleted. Image and security are shown as admission returned them. Other fields that admission changed are named without their values, which can be secret. A dry run that changes the command, the arguments, the terminal, the target or another ephemeral container is refused.

A Pod's owner is named. Its template does not change, so a replacement Pod has no debug container.

### Execution

Rust repeats the source, connection, UID, resourceVersion, permission and dry-run checks, and then sends the patch once. Any difference from the review means that nothing is written.

"Accepted" means that the container is in the Pod spec. Its start, a failing image pull and its end are read from the kubelet's status and shown apart from that.

A lost answer is shown as unconfirmed and never sent again. Rust chose the container name before the write, so a read of the Pod shows whether it arrived.

### Attach

`start_debug_attach_session` joins the shell that already runs. It is an exec session in the registry of ADR 0005: the same terminal, sizes, input limits, cleanup and list. It requires the Pod UID and the exact container, and Rust checks both again each time. The container must be ephemeral, running and have a terminal. Any other container is refused, because attach would send input to the application itself.

The action that names the container and Pod is the confirmation. No new process starts.

Closing the terminal detaches, and the shell keeps running so that a lost connection can attach again. Typing `exit` ends it for good. The UI says so.

Attach never runs on its own. It is not restored after a restart, output is not stored, and the MCP server has no debug container tool.

## Consequences

- Pods without a shell can be inspected without leaving KubeCove.
- Every use leaves an entry in the Pod until it is replaced. Repeated use adds more.
- A shell that nobody ends keeps using resources in the Pod.
- A Pod that changes often, such as one in a crash loop, can invalidate a review. The user reviews it again.
- A target that is not running can keep the debug container from starting.
- The vetted image tags need regular updates here and in Rust.

## Alternatives

- **A copy of the Pod**, as `kubectl debug --copy-to` makes: it leaves the original alone, but starts the application twice with its real identity and Secrets. Left out.
- **A debug Pod on a Node:** it reaches the host and needs its own decision.
- **Refusing Pods with `hostPID`:** stricter, but it blocks the Node agents, and whoever may add the container can do so with `kubectl debug` anyway.
- **Pinning the listed images by digest:** stronger, but a digest is harder to recognize in the review and tags of these images are not normally moved.

## Separate choices

1. **Typed image references** are allowed with the warning, because clusters without access to Docker Hub need their own registry. The alternative is the fixed list only.
2. **General is the default profile**, as in `kubectl debug`. The restricted Pod Security Standard refuses it, and the user then picks Restricted. The alternative is Restricted by default, which cannot look into a target that runs as root.
3. **There is no `netadmin` profile** until a concrete need shows up.

## Failure modes to verify

Tests with a mock API server cover a denied or lost permission, an admission refusal, a replaced or changed Pod, a changed connection, source or dry run, a replayed review, an ended session, a lost answer each refused Pod state and the review of a Pod with `hostPID` or `hostNetwork`. They also cover an attach to another Pod, to an application container and to an ended container.

Kind still has to prove on a real cluster:

- The subresource enforces the UID and resourceVersion preconditions, also for a dry run.
- Pod Security refuses the General profile in a restricted namespace, and Restricted starts there.
- A terminal attaches, resizes, survives a dropped connection and attaches again.
- Cleanup after a disconnect closes the attach and leaves the container running.
