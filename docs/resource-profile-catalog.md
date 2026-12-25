# Resource profile catalog evaluation

Issue #944 asks whether KubeCove should offer a catalog of resource profiles in Wave 4. This page answers that from the two bundled profiles and a third one that exists only in tests.

**Recommendation: keep profiles bundled and add them one at a time. Do not build a downloadable catalog in Wave 4.** The format scales to more kinds without client work. A download adds a trust boundary and saves little while a profile is about 50 lines of reviewed JSON.

## What the three profiles show

- One JSON file per profile is enough. [`profiles/data/`](../rust/crates/inspection/src/commands/profiles/data) holds KEDA `ScaledObject` and cert-manager `Certificate`. Rust checks each file before use and refuses unknown keys, unsafe paths and links to a kind the file does not declare.
- Neither client names a kind. The Rust test `a_third_profile_works_from_its_data_alone` and the shared scenario `resource-profiles.third-profile` cover a kind that no client knows. Its switch, compatibility check and links work like the others.
- The compatibility check comes from the same data, so a new profile gets it without extra code.

## Candidates

The columns come from each project's CRD on its default branch, read on 2026-12-24. Every kind is namespaced and has one served version.

| Kind | Fits the format | Gives beyond the generic view | Order |
| --- | --- | --- | --- |
| External Secrets `ExternalSecret` (`external-secrets.io/v1`) | Yes: conditions, refresh time, store and target Secret | Why a Secret that a workload uses is stale or missing | First |
| CloudNativePG `Cluster` (`postgresql.cnpg.io/v1`) | Mostly: conditions, phase, ready instances, current primary | Which Pod is primary. It owns Pods directly, so links from a workload need a new rule | Second |
| Vertical Pod Autoscaler (`autoscaling.k8s.io/v1`) | Partly: the recommendation is a list of objects | Little until the format can show a small table | Later |
| Argo Rollouts `Rollout` (`argoproj.io/v1alpha1`) | No: it is a workload with steps, revisions and analysis | It needs rollout diagnosis, not a profile | Not as a profile |
| Prometheus Operator `ServiceMonitor` (`monitoring.coreos.com/v1`) | No: it selects by label, and links go by name | Little | No |

## What would change the recommendation

Consider a catalog when users need kinds that KubeCove cannot ship, for example internal CRDs. Start with profiles the user imports from a local file, checked by the same rules. That needs its own decision record, because a profile decides what KubeCove reads and imported data is not reviewed. The record must cover:

- a limit on which kinds a link may name, with Secrets still read by metadata only
- who may add a profile on a shared server
- a version for the format, and what happens to a file that a newer format refuses
- how the UI marks a profile that KubeCove did not ship

Downloaded profiles also need signing, updates and removal. Code, templates and commands stay out of the format in every case.

## Limits today

- A profile covers one kind and exact versions. A served version it does not list shows the generic view, and the check in Settings says so.
- Links from workloads list the profiled kind in one namespace, up to 500 objects for each profile. More profiles with such links mean more list requests for each opened workload, so a switch in Settings turns each one off.
