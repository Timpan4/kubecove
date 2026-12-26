# ADR 0055: Fleet comparison, API compatibility and certificate dates

## Status

Accepted on 2026-12-24 under the owner's delegation for roadmap Waves 2 and 3.

It holds three separate choices, and each can be removed without the others:

1. The read-only Fleet page over every context of a workspace.
2. Certificate dates from webhook CA bundles and, on request, from TLS Secrets.
3. Environment and team labels for contexts, stored on the user's device.

The first qualifies the scope limits of [ADR 0033](0033-multi-context-resource-views.md), and the third adds a field to the document of [ADR 0030](0030-gpui-local-preferences.md).

## Context

A workspace can hold several contexts, but KubeCove cannot show how they differ. Before an upgrade, a user has to compare versions, add-ons, unhealthy workloads, Node headroom and certificate dates by hand, and work out which API versions the next Kubernetes release removes.

A page over several clusters has three risks. One slow cluster can hold up the others, missing data can look healthy, and a list of clusters can turn into a list of targets.

## Decision

### Reads

Two commands each read one context. No command accepts several.

| Command | Reads |
| --- | --- |
| `get_fleet_context` | `/version`, Deployments, StatefulSets, DaemonSets, Nodes, assigned Pods, cert-manager Certificates, both webhook configuration kinds, and TLS Secrets on request |
| `get_fleet_api_compatibility` | `/version`, `/apis`, the API groups in the bundled table, and object metadata of the kinds that a target version changes |

- A client starts one call per context and shows each answer as it arrives.
- Each list covers the whole context. If Kubernetes denies that, KubeCove lists the namespaces of the workspace instead. Nodes and Pod requests have no such fallback, because a sum over some namespaces says nothing about a Node.
- Lists are paged and capped. A list that reaches its cap is reported as incomplete.
- Each group of reads reports its state and known count. What is missing is a separate list with the permission, namespace and reason. An unread count is absent, never zero.
- A context that does not answer at all is an error, not an empty report.
- Gap messages are KubeCove's own sentences. Server text can quote other data, so it stays out.

### Comparison

The user chooses the baseline. The client compares two reports it already holds, without another read. A value that either side could not read compares as unknown. If only part of a side was read, two contexts count as different only when one was read completely and the other shows a version that it lacks.

An add-on is recognized by the image repository of its workload. Its version comes from the image tag, else from the `app.kubernetes.io/version` label, and the report says which. An image pinned only by digest has no version. A mirrored image under another name is not recognized.

### Certificate dates

| Source | Date |
| --- | --- |
| cert-manager Certificate | `status.notAfter` |
| Webhook `caBundle` | The last end in the bundle, because any certificate in it can verify the server |
| TLS Secret | The end of the first certificate in `tls.crt` |

Rust reads the end date from the certificate's DER encoding and drops the rest. It checks no signature and makes no statement about trust. Clients receive the object, the date and the days left. They never receive certificate bytes, subjects or keys.

A certificate counts as expiring within 30 days of its end, unless cert-manager plans to renew it later than now.

TLS Secrets need more care. Kubernetes cannot return `tls.crt` without `tls.key`, so listing them brings private keys into the memory of the KubeCove backend, and the cluster can record the read in its audit log. KubeCove therefore:

- does not list them by default
- asks first, naming both facts
- requests only Secrets of type `kubernetes.io/tls`
- skips `tls.key` while decoding, although the response text that held it is not wiped from memory
- keeps the answer only while the page is open, and never stores it

CA bundles of APIServices and of CustomResourceDefinition conversion webhooks are not read.

### API compatibility

The backend bundles a table of deprecated and removed built-in API versions. It comes from the lifecycle declarations in the Kubernetes API packages and from the [deprecated API migration guide](https://kubernetes.io/docs/reference/using-api/deprecation-guide/). It was checked against Kubernetes 1.38. KubeCove does not fetch it at run time, and says so when a target is newer than the table.

The default target is the minor version after the context's own. For each API version that the target deprecates or removes, the report keeps four facts apart:

| Fact | Source | What it does not prove |
| --- | --- | --- |
| Served | Discovery | That a client uses it |
| Kind installed | Discovery of any version of the kind | That objects exist |
| Stored objects | Metadata lists through a served version | Which version a client used |
| Evidence of use | `managedFields[].apiVersion`, or `apiVersion` in the last applied manifest | That the client still runs |

Only versions that are served or have evidence are listed. Missing evidence does not mean that nobody uses a version: a client that only reads leaves no trace. The API server metric `apiserver_requested_deprecated_apis` would show such clients, but it needs access to `/metrics` and is not read.

Kinds that controllers write, such as Leases and EndpointSlices, are searched only while the old version is still served. The last applied manifest is reduced to its `apiVersion` in Rust. Custom resources are not covered.

### No bulk target

Every finding, certificate and trace names one object with its context, API version, kind, namespace, name and UID. Opening it opens that object on its own context. The page has no selection and starts no operation. Groups and filters change only what is shown, and no command accepts a group or filter.

### Storage

Reports stay in memory. Only the labels are stored: up to 40 characters each for environment and team, per context name.

- The web UI keeps them in the browser's local storage.
- The desktop client adds an optional `contextLabels` field to its local document. The document version stays 2, so an older app version reports an error for a document with labels and leaves the file unchanged. Labels of a remote runtime last for the session.

Labels are the user's own text and never authorize anything. Two kubeconfig sources that use the same context name share its labels.

## TLS Secrets need a request

TLS Secrets are read only after an explicit request on each visit to the page. Without it, the page still shows cert-manager and webhook dates.

## Consequences

Opening the page costs about nine lists per context. Checking API versions costs one metadata list per affected kind, so it runs only when the user asks. The API table needs an update for each Kubernetes minor version.

## Failure modes to verify

- Equal namespace and workload names in two contexts are merged, or a finding opens the wrong context.
- An offline context looks empty and healthy, or delays the others.
- An unreadable namespace is counted as zero.
- A served version or stored object is presented as use.
- Certificate or key bytes appear in a report, log or error.
- TLS Secrets are listed without a request.
