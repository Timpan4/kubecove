# ADR 0053: Optional OpenCost allocation

## Status

Accepted on 2026-12-24 under the owner's delegation for roadmap Waves 2 and 3.

Depends on [ADR 0052](0052-external-metrics-providers.md) for providers, transport, credentials and limits. Removing this record leaves metric history unchanged.

## Context

[OpenCost](https://opencost.io/docs/integrations/api/) reports what workloads cost. Its answer covers the whole cluster and does not follow Kubernetes RBAC. A missing interval or price is easy to read as zero cost.

## Decision

KubeCove reads `GET /allocation` from a provider the user or operator registered as OpenCost. It prices nothing itself. Without a provider, use stays in CPU and memory units.

- **Access:** a request for namespaces needs `list pods` in each of them. Refused ones are left out and named. The whole cluster needs `list pods` in every namespace.
- **Filtering:** OpenCost sends all namespaces to Rust. Only permitted ones reach the client.
- **Clusters:** a provider that reports several clusters is refused until its profile names one with the label `cluster`.
- **Intervals:** windows up to two days are read by the hour, longer ones by the day, up to 30 days. An interval that is empty, left out or less than 90% covered is a gap with its times.
- **Prices:** if a row used CPU or memory at a cost of zero, its price is treated as missing. The row then shows no cost, because a partial sum would look exact.
- **Idle cost:** belongs to the cluster, so it appears only in a cluster-wide request.
- **Currency:** the allocation API reports none, and the view says so. KubeCove does not guess one.
- **Pods:** OpenCost reports cost by workload. For a Pod, ReplicaSet or Job, KubeCove follows the controller references by UID with the user's own access. It shows the owner's row and says that it covers all Pods of that owner. If an owner cannot be read, no cost is shown and the view says why. The owner is never guessed from a name.
- **Method:** the view states that OpenCost charges the larger of requests and use.

## Consequences

- A cluster that is priced at zero on purpose reads as "no price".
- The cost of a workload includes storage, network and other parts that OpenCost adds to its total. The CPU and memory columns do not explain all of it.
- The answer for a large cluster can exceed the response limit. The view then asks for a shorter range.

## Owner decision

1. **Zero prices.** Recommended: treat them as missing. The other option shows zero and risks presenting an unavailable estimate as free.
2. **Currency.** Recommended: show none. A currency field in the provider profile can follow.

## Proof

Unit tests cover added intervals, missing and empty intervals, missing prices, no data, refused namespaces and several clusters. The field names follow the published example. A real OpenCost answer, including idle cost and empty intervals, has not been checked.
