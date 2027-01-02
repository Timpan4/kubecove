# ADR 0011: Rolling Kubernetes support

## Status

Accepted. Amended on 2026-10-21, 2027-01-01 and 2027-01-02.

## Context

KubeCove uses Kubernetes discovery and dynamic resources across server versions. A new Kubernetes release can ship before Kind publishes its node image. A real API server can verify discovery, permissions and resource access during that gap. Workloads, networking and storage require a cluster with nodes.

## Decision

KubeCove targets the [three most recent upstream Kubernetes minors](https://kubernetes.io/releases/) for full cluster validation. A target starts with API server support if its Kind image is pending.

Server CI covers every minor from the oldest version still receiving [Amazon EKS extended support](https://docs.aws.amazon.com/eks/latest/userguide/kubernetes-versions.html) or [Azure AKS long-term support](https://learn.microsoft.com/en-us/azure/aks/supported-kubernetes-versions) through the latest upstream release. These calendars determine how long we retain older minors. Tests use upstream Kubernetes binaries and do not certify provider-specific features.

<!-- kubernetes-versions -->
KubeCove supports Kubernetes **1.32 through 1.38**. We test per-user access against each real API server. From 1.38 we also test Fleet reads after removal of `resource.k8s.io/v1beta1`.

- **Full cluster validation** runs on 1.36 and 1.37 with workloads, networking and storage.
- **API server validation only** covers 1.32, 1.33, 1.34, 1.35, and 1.38.
- Kind validation is pending for 1.38.
<!-- /kubernetes-versions -->

### How a minor qualifies

**API server support** can start before a Kind image is available. Pin the controller-tools envtest release and its SHA-512 checksum in the [version file](../../e2e/kubernetes-versions.json) used by [server CI](../../.github/workflows/ci.yml). Verify the running API server version and pass the [per-user access tests](../../e2e/per-user-access/README.md) against it. Document the tested behavior and any gaps. This lab checks authorization for operations such as Pod exec and port forwarding without running containers or opening live sessions.

**Full cluster validation** requires a digest-pinned Kind node image for each minor in the [real E2E matrix](../../.github/workflows/e2e.yml). The [Kind lab](0012-production-shaped-e2e-lab.md) verifies runner checksums and must pass the entire matrix before promoting a minor. The default real test targets 1.36. Nightly, manual and release runs exercise every minor in the Kind matrix.

The [daily refresh](../../.github/workflows/kubernetes-versions.yml) can add stable minors and upgrade patches. It opens a signed PR with the version file and the two support summaries. Only the exact PR and commit prepared by that run can merge automatically, after server CI, Parity, CodSpeed and the full Kind matrix pass.

Keep existing coverage until a maintainer reviews both provider calendars. Move minors that leave the upstream three to API server coverage in a maintainer PR. Retire a minor only once it falls outside both windows. Update the version file, regression tests, default lab version if needed and both support summaries together.

### History

- The initial Kind matrix covered 1.34 through 1.36.
- On 2026-10-21, KubeCove added 1.37 and retained 1.34.
- On 2027-01-01, KubeCove separated API server support from full cluster validation, expanded API coverage to 1.32 through 1.38 and moved 1.34 and 1.35 out of the required Kind matrix.

## Consequences

Users can see which features have been exercised before a Kind image ships. Versions outside the table may work but carry no compatibility commitment. KubeCove compatibility does not extend the [upstream Kubernetes patch lifecycle](https://kubernetes.io/releases/patch-releases/) or a vendor's support period.
