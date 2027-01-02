# Changelog

All notable KubeCove beta releases are documented here. GitHub release notes
should mirror the matching version section.

## 0.18.7 - 2027-01-02
### Added

- Refresh Kubernetes versions and merge verified updates.
- Support Kubernetes 1.38 and test API compatibility back to 1.32.

### Fixed

- Recheck main before merging Kubernetes bumps and verify the resulting parent.
- Patch zbus and zgvariant to clear RustSec audits.

### Maintenance

- Stop both control plane processes when version discovery fails.
- Isolate parallel envtest ports and wait for etcd readiness.
- 1 dependency update (#1094).

## 0.18.6 - 2026-12-31
### Improved

- Retry Helm YAML from the affected document group.
- Speed up Helm parsing, train release builds and trim Rust debug info.

### Fixed

- Clear frontend audit failures blocking release preparation.
- Sync Bun fetches with the minimatch audit update.
- Update minimatch, zbus and zvariant to clear dependency audits.

## 0.18.5 - 2026-12-29
### Improved

- Open Pod exec inline and dock the running shell on demand (#1069).
- Keep resource panels steady during watch reconnects and rollouts (#1068).
- Clarify locked resource actions and separate API errors from previous results (#1067).

### Fixed

- Unblock patch releases by updating zbus and restoring full audit coverage (#1082).

### Maintenance

- 6 dependency updates (#1076, #1077, #1079, #1072, #1070, #1073).

## 0.18.4 - 2026-12-27
### Fixed

- Restore macOS release bundles and give ARM64 Nix builds more memory (#1065).

## 0.18.3 - 2026-12-26
### Added

- Install, upgrade, roll back and uninstall Helm releases.
- Change and administer GitOps definitions through reviews.
- Run multi-object Plans, manifest projects and Node drain.
- Add debug containers and container file transfer.
- Compare clusters, explain access and capacity, and show metric history and cost.
- Serve registered clusters as the signed-in person (#1037).
- Keep each person's saved workspaces on the server (#1035).
- Per-user Kubernetes access with OIDC, User objects and a Helm chart (ADR 0056) (#1023).

### Improved

- Share KubeCove design components and visual checks across GPUI and Svelte (#1063).
- Require unverified completion when upload verification is absent.
- Scope denied-request wording to resource details and verify stale decisions.
- Reject conflicting cluster labels across metric templates.
- Locate the denied details alert by its updated title.
- Distinguish a denied details request from a later access check.
- Keep cluster identities distinct and expose cost, capacity and access evidence.
- Show all parity failures and skip routine web screenshots in agent runs (#1059).
- Refresh the ownership map without listing unchanged kinds (#1056).
- Resume dropped live connections at once (#1053).
- Read a remote server's lists side by side (#1050).
- Gzip large lists from kubecove-server (#1047).
- Read several namespaces at a time when cluster-wide lists are denied (#1048).
- Review each permission once when opening resource actions (#1049).
- Run bun test in four processes and shorten the interrupt test's waits (#1040).
- Export the parity fixture without idle waits (#1042).
- Run the fast E2E spec files four at a time (#1041).

### Fixed

- Restore reviewed Helm safeguards and parity coverage after stack retarget.
- Prevent clipped descenders on ownership map cards (#1062).
- Unresponsive Argo CD connection inputs and add Quick setup to both clients (#1061).
- Add Cmd+Q and standard macOS menu shortcuts (#1060).
- Preserve concurrent workspace changes, recover live views and reject broken updates (#1058).
- Preserve workspace edits, separate replacement Pod logs and correct delivery status (#1057).
- Stop claiming an Argo CD revision is from an earlier source (#1055).
- Stop warning about Argo CD apps that are already in sync (#1046).
- Let saved workspaces drop contexts and namespaces that no longer exist (#1045).
- Zoom the ownership map with a trackpad pinch (#1044).

### Maintenance

- Drop six more tests that cannot catch a regression (#1054).
- Delete tests that cannot catch a regression and stop two long waits (#1051).
- Build the Nix package without link-time optimization in checks (#1043).
- Rerun the nightly macOS E2E job when GitHub finds no runner (#1034).
- 3 dependency updates (#983, #1025, #1052).

## 0.18.2 - 2026-12-25
### Added

- Reconcile, suspend and resume Flux objects after a review, and follow the result to the workload (#1018).
- Recover a blocked Argo CD delivery with one reviewed action, and see whether the workload really came back (#1015).
- Follow a failing request from its path to the Pods, recent changes and logs that explain it (#1014).

### Improved

- Record parity coverage without an instrumented GPUI build (#1021).
- Link local GPUI builds with line-table debug info (#1022).

### Fixed

- Keep workspaces, pins and settings intact when the web client is open in several tabs (#1016).
- Reach buttons, tabs and menus in the desktop app with Tab, and press them with Enter or Space (#1012).
- Correct rollout, Helm and Flux status, and read only the selected namespaces on desktop (#1011).

### Maintenance

- Skip Parity, CodSpeed and E2E on main pushes that cannot affect them (#1020).
- Satisfy the lints of Rust 1.101 (#1017).
- 2 dependency updates (#1024, #1026).

## 0.18.1 - 2026-12-24
### Added

- Find out why the desktop app closed or did not start in a local crash log (#1008).
- Put the section that explains the problem first in resource details (#1000).
- Keep terminals and logs open in a dock and read logs of several Pods (#999).
- Keep a history of observed changes and add KEDA and cert-manager details (#998).
- List deliveries across contexts, compare them and find what uses a source (#997).
- Save resource views and filter resources by typing (#996).
- Show Gateway API evidence and the configured path to a workload (#995).
- Show GitOps controller health and Flux image and notification evidence (#994).
- Explain failed rollouts, unbound storage, pending Pods and failed Jobs (#993).
- Show what holds a delivery in resource details, and columns that CRDs declare (#991).
- Trace Argo CD and Flux deliveries and list disruption budgets and quotas (#990).

### Fixed

- Start on Ubuntu 24.04, Debian 13, Fedora 43 and Windows PCs without the Visual C++ runtime, with no extra console window on Windows (#1006).

### Maintenance

- Keep validation messages and redraws out of the YAML editor check (#1007).
- Update axios and document the domutils audit exception (#1001).
- 2 dependency updates (#1003, #1004).

## 0.18.0 - 2026-12-22
### Improved

- Load large clusters faster, with a smaller download and lower memory use on desktop and server (#987).
- Remove GitButler hooks and simplify the public contributor guide (#986).

### Maintenance

- Refresh README and wiki screenshots and add a wider social preview (#988).

## 0.17.9 - 2026-12-22
### Improved

- Inspect HorizontalPodAutoscalers from Workloads (#967).
- Compare normalized resource configurations across objects and contexts (#964).
- Inspect namespace and cluster Events and verify involved objects (#965).
- Inspect NetworkPolicies from the Network sidebar (#966).
- Distinguish fetched, attempted and applied Flux revisions (#969).
- Explain why a saved forward’s Service port was cleared (#962).
- Show the failing container and kubelet message for Pod image pulls (#968).
- Explain when saved forwards can be started (#963).
- Open scoped Pods from the Namespaces table (#961).

### Fixed

- Desktop smoke TLS on OpenSSL 1.1.1 (#979).

### Maintenance

- Refresh flake.lock and bun.nix (#927).
- 5 dependency updates (#982, #980, #984, #974, #975).

## 0.17.8 - 2026-12-21
### Improved

- Show custom owners and shared resources on the ownership map (#972).
- Clear stale namespaces when switching workspace contexts (#971).

### Maintenance

- 3 dependency updates (#977, #973, #976).

## 0.17.7 - 2026-12-20
### Fixed

- Scope custom resource requests to each context (#960).

## 0.17.6 - 2026-12-18
### Fixed

- Nix builds of the desktop app work again (#958).

## 0.17.5 - 2026-12-18
### Improved

- The desktop app needs about half the CPU time per frame, and picks up GPUI's macOS frame-timing fixes (#954).

### Fixed

- Reject official gpui_ crates in the server GUI-free check (#956).

### Maintenance

- 3 dependency updates (#948, #955, #947).

## 0.17.4 - 2026-12-18
### Fixed

- Pin macos-15 arm64 runner to avoid macos-latest queue hangs.

### Maintenance

- 2 dependency updates (#950, #931).

## 0.17.3 - 2026-12-15
### Improved

- Remove dead code, unused deps, and duplicate helpers (#876).
- Show why a kubeconfig sign-in plugin failed (#861).
- Retry failed nightly patches from current main (#925).

### Fixed

- Revoke session access, reauthorize actions and redact sensitive errors (#918).

### Maintenance

- 1 dependency update (#914).

## 0.17.2 - 2026-12-15
### Improved

- See what changed before you install an update. The update menu now shows release highlights, and new patches are prepared overnight (#913).
- Resource watches and live sessions now clean up more reliably when you switch views or disconnect (#920).

### Maintenance

- Update the server’s ECDSA dependency to 0.17.1 (#920).
- Refresh the Nix lockfile and improve CI cleanup (#865, #924).
- 10 dependency updates (#923, #922, #921, #917, #915, #916, #901, #908, #902, #898).

## 0.17.1 - 2026-12-12
### Added

- Filter command palette results by category and press Alt+P (Option+P on macOS) to preview the selected result without opening it (#910).

### Improved

- Keep Owner and Kind group headers visible while scrolling the resource table. Expand GitOps details and topology warnings when you need them (#911).

### Fixed

- On wide screens, the map is back on the left and the resource table on the right. Opening the inspector moves the table below the map in both the desktop and web apps (#911).

## 0.17.0 - 2026-12-12
### Added

- View StatefulSet logs and compare revisions, including container image changes (#905, #906).
- Inspect Pod diagnostics and ConfigMap previews, and see known GitOps ownership when reviewing a deletion (#905).
- Choose a Pod's TCP port from suggestions, open previous container logs and filter logs by a custom time range (#905).

### Improved

- Keep the resource table visible while inspecting an item. Group rows by owner, by owner and kind, or use a flat table (#904).
- Find actions and Compare contexts in the command palette. Return to the multi-kind picker without losing filters (#905, #906).
- Review affected live sessions before switching workspaces or contexts, and find retained sessions under their original context (#905, #906).
- Keep timestamps and range inputs in the same time zone. Keep HTTPS links consistent across the inspector and live sessions (#906).

### Fixed

- Switching contexts no longer rewrites a saved workspace. Group comparison opens reliably, and deleting a workspace asks for confirmation (#891).
- Stay preserves unsaved YAML and action edits. Discard continues the requested navigation while keeping separate session confirmations intact (#893, #906).
- Require a new resource action review when the resolved Kubernetes connection changes (#888).

## 0.16.4 - 2026-11-25
### Release

- Prepared KubeCove beta release metadata.

## 0.16.3 - 2026-11-24
### Release

- Prepared KubeCove beta release metadata.

## 0.16.2 - 2026-11-24
### Fixed

- YAML editor height and show whitespace markers (#845).

## 0.16.1 - 2026-11-24
### Improved

- Complete #837 follow-ups across live streams, GPUI, and Svelte (#842).
- Accelerate backend, GPUI, frontend, and CI while condensing architecture (#837).
- Keep resource freshness notices from flashing (#820).

### Fixed

- Rename rbacVerifier.svelte.ts to avoid case-insensitive collision (#843).

## 0.16.0 - 2026-11-22
### Added

- Import Tauri 0.15.1 migration snapshot on startup (#812).
- Consolidate GPUI desktop app identity to KubeCove for 0.16.0 (#811).

### Improved

- Move src-tauri to rust (#815).
- Remove Tauri dependency while keeping Svelte web and GPUI desktop (#803).

### Fixed

- Accept absent skipped background steps when reusing a Rust pass (#813).

## 0.15.1 - 2026-11-22
### Improved

- Decouple GPUI release, signing, update feed, and Nix from Tauri (#799).

## 0.15.0 - 2026-11-21
### Added

- Add in-app GPUI upgrade bridge (#800).
- Fold sidebar branches open and closed by height (#735).

### Improved

- Shrink server and GPUI release binaries and speed up runtime hot paths (#797).
- Keep GPUI CI test phases in one smaller object bundle.
- Keep submit-only callbacks out of speed draw counts.

### Fixed

- Parity artifact validation and E2E failure reporting.
- Keep late commands with recorded interactions (#786).
- Parity resource lookup with an open detail (#789).
- Key Forward controls by session ID.
- GPUI Clear with origin mode and a blank pending wrap (#785).
- Carry Helm targets through leave guards (#763).
- Web interaction command attribution (#762).
- Keep URL path case in new Argo CD profile ids (#760).
- Keep the saved cursor across reflow and clear the exec terminal like xterm (#754).
- Keep late commands and inert-input paints in interaction recordings (#758).
- Keep the toolbar and kind picker above the no-scope state (#757).
- Pair fixture rows with their version and drop abandoned held reads (#751).
- Keep an unsaved YAML draft when relaunching after an update (#759).
- Bound speed reads and control requests, and count draws inside actions (#756).
- Size the launcher Retry and error panel buttons like the web (#755).
- Give scaled replicas unique identities and lock out parity during frame commands (#752).
- Read the whole YAML document in web YAML checks (#749).
- Fail remote connection tests when an expected request never arrives (#753).
- Collapse a kind group across every Helm release when not grouped by GitOps (#747).
- Keep the verifier usable with no selection and on Roles (#742).
- Reload the settings file after a failed load (#740).
- Record compiled GPUI Rust files so their changes run the full suite (#748).
- Name recorded targets by call site, not element id (#745).
- Announce the hidden-selection hint on the focused row (#741).
- Key live-session popover ids by session id (#743).
- Number an empty hunk range from the line before it (#739).

## 0.14.6 - 2026-11-17
### Added

- Slide the segmented pill and the tab line to the chosen option (#734).
- Animate overlay enter and exit (#732).
- Motion for loading and live data changes (#728).
- Ease control state changes as the web client does (#727).
- Move the selected path's dashes and pulse toward resources in progress (#726).

### Fixed

- Keep the unavailable kubeconfig Save button from fading on hover (#733).
- End stalled update requests and keep the install after a failed relaunch (#718).
- Open Helm releases and GitOps Applications in their own context and namespace (#721).
- Keyboard access for table controls, log rows, terminal, kind order and Map context (#725).
- Refresh kubeconfig inventory after a source change (#724).
- Ask saved profiles for their own credential on reconnect (#713).
- Match observed grants to the reviewed identity (#723).
- List each context without metrics on the card (#716).
- Derive Argo sync policy from the automated block (#714).
- Keep the API version of saved workspace kinds (#719).
- Keep Cancel usable while a remote session opens (#715).
- Inherit annotation-only GitOps owners through ownerRef (#717).
- Keep a running resource action alive when its detail closes (#720).

## 0.14.5 - 2026-11-16
### Improved

- Resource deletion confirms in one dialog without typing the resource name, in the Svelte and GPUI clients (#703).

### Release

- Dependency updates: kube 5.1.0, rmcp 3.10.0, sysinfo 0.40.3, `@tauri-apps/plugin-opener` 2.7.3, bits-ui 2.21.0, Vite 8.3.8 and Biome 2.6.7 (#706, #707, #708).

## 0.14.4 - 2026-11-14
### Fixed

- Isolate parity retry checks from polling (#700).
- Cancel obsolete runs and stabilize fast E2E (#699).

## 0.14.3 - 2026-11-14
### Fixed

- GPUI kubeconfig OIDC credential plugin discovery (#695).
- Refresh topology after live resource changes (#688).
- The parity web clock pause that failed when the page was slow (#684).
- Cache saves on main and the review findings from #678 (#681).

## 0.14.2 - 2026-11-12
### Fixed

- Open live watches before the rows load (#670).

## 0.14.1 - 2026-11-11
### Fixed

- Steady live updates, Tauri live menu, app icon and map selection pan (#664).

## 0.14.0 - 2026-11-10
### Added

- Native GPUI client with shared parity scenarios (#656).

### Release

- Use Mr Boxington in CI, release builds, and E2E (#648).

## 0.13.3 - 2026-11-05
### Improved

- Cut desktop and headless memory on large clusters (#646).

## 0.13.2 - 2026-11-04
### Release

- Prepared KubeCove beta release metadata.

## 0.13.1 - 2026-11-04
### Improved

- Index-based topology build, hoisted Intl formatters, and per-row sort keys (#641).

## 0.13.0 - 2026-11-03
### Added

- Read-only MCP server for desktop and kubecove-server (#633).
- Grafana dashboard for kubecove-server metrics (#629).
- Prometheus metrics listener for kubecove-server (#625).
- Structured and JSON logging for kubecove-server (#624).

### Improved

- Replace implicit state machines with explicit unions (#635).

### Fixed

- Describe topology owners as unloaded rather than missing (#632).
- Detect providers on clusters with null discovery verbs (#630).

## 0.12.13 - 2026-11-01
### Improved

- Reuse CI caches and patch vulnerable tooling (#621).

### Fixed

- Run required checks for automated release PRs (#623).
- Recover desktop credential plugin paths (#620).

## 0.12.12 - 2026-10-30
### Fixed

- Keep kubeconfig exec authentication responsive (#618).

## 0.12.11 - 2026-10-30
### Improved

- Keep rollout views current and show blue lifecycle progress (#616).

## 0.12.10 - 2026-10-28
### Added

- Set up Argo CD connections per workspace with Service discovery (#614).
- Redesign the Pod Exec tab as a terminal card with session tabs (#602).

### Improved

- Remove TypeScript 6 from frontend checks (#604).
- Remove dead code and merge duplicated Rust helpers (#605).
- Share the optional topology list error predicate (#596).
- Resolve cluster access once per request and name clients by intent (#595).
- One Port Forward Lifecycle and scope rule for every forward (#592).
- Resource action review session and one kind identity module (#597).
- One Argo inspection entry point and declared live view refresh (#594).
- Build built-in resource summaries through one projection (#591).
- Deepen the query catalog and finite-read lifecycle (#589).
- Declare each command once for Tauri IPC and server HTTP (#590).

### Fixed

- Show the resource diff as apply-clean YAML (#613).
- Keep unchanged watches when the resource scope changes (#593).

## 0.12.9 - 2026-10-22
### Added

- Record interaction frame timing and DOM churn (#587).

### Fixed

- Prefer newer host WebKitGTK in the AppImage (#586).

## 0.12.8 - 2026-10-22

Includes the changes from 0.12.7, which was tagged but not published.

### Fixed

- Build the full headless server container image with its embedded browser UI again (#584).

## 0.12.7 - 2026-10-22

Includes the changes from 0.12.6, which was tagged but not published.

### Improved

- Make the Linux app and headless browser client faster and lighter (#578):
  - Resource details open about four times faster.
  - Busy log streams arrive in batches and no longer stall the UI.
  - The renderer uses less memory.
  - GitOps and Helm lists render only visible rows.
  - Resource lists load through lighter typed reads.
  - Topology map panning stays smooth in WebKitGTK.
- Render at the monitor's refresh rate on Linux instead of WebKit's 60 fps preference. This takes effect when the GPU driver provides DRM vblank; on NVIDIA this requires `options nvidia_drm vblank=1` (#578).
- Serve the headless server's web assets precompressed with Brotli or gzip, with long-lived caching for hashed files (#578).

## 0.12.6 - 2026-10-21
### Improved

- Reduce cache and resource-summary allocations (#564).
- Split backend into domain crates (#563).

### Fixed

- Reject compromised eMudhra certificate chains in WebPKI-backed TLS clients, including Linux and raw Rustls paths (#575). macOS and Windows platform-verifier paths still require operating-system trust updates.
- Update the development toolchain's redirect handling dependency to fix credential-header disclosure vulnerabilities.
- Sign Nix lock refresh commits with the default token (#559).

## 0.12.5 - 2026-10-14
### Added

- Redesign resource Actions tab with batched dry-run review (#554).

### Fixed

- Open resource details from table rows (#551).

## 0.12.4 - 2026-10-13

Includes the changes from 0.12.2 and 0.12.3, which were tagged but not published.

### Added

- Order resource table groups with draggable kind lanes (#541).

### Fixed

- Reveal sidebar navigation when visible (#533).
- Separate sidebar navigation from expansion (#532).
- Keep the Incident Cockpit action and its focus ring fully visible when reached by keyboard (#547).

### Release

- Include server version metadata in generated release PRs.
- Create verified release commits through GitHub's API so signed-commit protections allow generated release PRs to merge.
- Read Nix desktop and server dependencies directly from Cargo lockfiles so version bumps do not require vendor-hash updates.
- Wait for keyboard focus scrolling to finish before checking Incident Cockpit visibility in the fast E2E release gate (#544).
- Use the supported GitHub branch field when creating release commits (#545).
- Exercise nearest-edge keyboard scrolling and capture Incident failures before restoring the viewport (#547).

## 0.12.3 - 2026-10-12

Includes the changes from 0.12.2, which was tagged but not published.

### Added

- Order resource table groups with draggable kind lanes (#541).

### Fixed

- Reveal sidebar navigation when visible (#533).
- Separate sidebar navigation from expansion (#532).

### Release

- Include server version metadata in generated release PRs.
- Create verified release commits through GitHub's API so signed-commit protections allow generated release PRs to merge.
- Read Nix desktop and server dependencies directly from Cargo lockfiles so version bumps do not require vendor-hash updates.
- Wait for keyboard focus scrolling to finish before checking Incident Cockpit visibility in the fast E2E release gate (#544).
- Use the supported GitHub branch field when creating release commits (#545).

## 0.12.2 - 2026-10-12
### Added

- Order resource table groups with draggable kind lanes (#541).

### Fixed

- Reveal sidebar navigation when visible (#533).
- Separate sidebar navigation from expansion (#532).
- Include server version metadata in generated release PRs.
- Create verified release commits through GitHub's API so signed-commit protections allow generated release PRs to merge.
- Read Nix desktop and server dependencies directly from Cargo lockfiles so version bumps do not require vendor-hash updates.

## 0.12.1 - 2026-10-11
### Added

- Support independent concurrent server sessions across tabs and devices (#521).
- Optionally use each OIDC user's verified ID token for Kubernetes access (#521).
- Add quiet server startup for service managers (#516).

### Improved

- Show Pod logs as structured rows with selectable layouts (#528).
- Keep permitted resource watches live when other watches are denied by RBAC (#524).
- Reduce CRD discovery schema and response-buffer allocations (#525).

### Fixed

- Isolate session resources and remembered Argo CD credentials, recover stale browser sessions, and preserve OIDC refresh rotation and credential expiry (#521).
- Keep kubeconfig-source configuration under server-operator control (#521).
- Update frontend and Rust dependencies (#511, #512, #514).
- Install dependencies before release workflow tests and validate shared packaging and macOS build commands (#516).

### Release

- Publish full and slim native server archives for Linux x64, Linux arm64 and macOS arm64, and multi-architecture distroless server images (#516).
- Add Nix server packaging and refresh generated dependencies (#521, #527).

## 0.12.0 - 2026-10-11
### Added

- Run KubeCove on a remote host with the GUI-free Rust server and embedded browser app (#510).
- Connect the desktop app to a remote server, including laptop-local port forwards (#510).
- Choose token, Cloudflare Access or OIDC sign-in, with an Authentik deployment guide (#510).
- Store credentials privately on Unix hosts without a desktop keyring (#510).

### Improved

- Keep readable workspace resources visible when Kubernetes RBAC denies some resource types (#510).
- Keep workspace creation controls reachable on mobile browsers (#510).

### Fixed

- Update vulnerable dependencies and fix CI checks (#510).
- Verified security scan findings (#506).

### Release

- Publish full browser/server and slim API-only container images to GHCR (#510).
- Attach standalone server archives for Linux x64, macOS x64 and macOS arm64 (#510).
- Document operator-managed Kubernetes and k0s deployments (#510).

## 0.11.3 - 2026-10-01
### Added

- Show redacted backend cache statistics in Settings diagnostics (#490).

### Improved

- Make resource incident timelines compact and expandable (#498).
- Retain inactive resource, topology, and metrics data for five minutes (#497).
- Load inactive screens and resource inspection on demand (#487).

### Fixed

- Exclude Linux thread tasks from application usage totals to avoid counting shared memory repeatedly (#488).
- Align the Tauri JavaScript API with the Rust API (#489).
- Update frontend dependencies and patch inherited security vulnerabilities (#485, #486, #497, #499).

### Release

- Run CodSpeed benchmark suites in parallel while preserving benchmark coverage (#499).
- Record frontend memory retention and stable release footprint measurements (#491, #492).
- Complete the Obscura browser smoke check used by the fast E2E suite (#485).

## 0.11.2 - 2026-09-28
### Improved

- Read resource details and YAML through one module.
- Read built-in kind metadata from one catalog.
- Share resource identity and matching in one module.
- Remove change-gate checkout and unnecessary docs setup (#463).

### Fixed

- Bind YAML previews to current request.
- Compare reviewed YAML apply requests.
- Cancel YAML draft reads on workspace change.
- Reject mismatched API versions in resource lookup.
- Bind Argo writes to the revalidated Application.
- Distinguish readable empty Helm storage.
- Update Nix cargo vendor hash.
- Reject custom kinds on the YAML command like the backend.
- Warn when the storage fallback could not discover namespaces.
- Ignore a dry run whose draft changed before it returned.
- Serve YAML for CustomResourceDefinition rows.
- Execute confirmed Kubernetes-transport operations on the operation client.
- Report unreadable Helm storage beside partial release lists.
- Redact last-applied annotation on connected Secret payloads.

## 0.11.1 - 2026-09-20
### Fixed

- Live updates, cache refresh, and Argo CD operation tracking (#457).

## 0.11.0 - 2026-09-11
### Added

- Add reviewed RBAC risk context (#398).

### Improved

- Split resource table model (#404).
- Improve compact shared layouts (#400).
- Skip irrelevant CI jobs (#396).
- Deepen GitOps and resource reads (#334).

### Fixed

- Preserve structured watch error details (#439).
- Open ReplicaSet details from topology (#438).
- Load ReplicaSet details and YAML (#436).
- Move health status details into badge tooltips (#435).
- Preserve Rust error contracts and resource lifecycles (#431).
- Show actionable workspace connection errors (#391).
- Correctness, security, and performance findings from /improve audit (#389).
- Incident Cockpit layout in compact windows (#387).
- RBAC cockpit actions in compact windows (#385).
- Preserve compact navigation state (#384).
- Prevent resource graph scroll trapping (#383).
- Update v0.10.10 Nix vendor hash (#382).

## 0.10.10 - 2026-08-19
### Fixed

- Retain release vendor hash gate (#380).
- Skip trusted release PR checks (#377).

## 0.10.9 - 2026-08-19
### Added

- Add sourced health assessments across Kubernetes, GitOps, Argo CD, incident, and workspace surfaces (#370, #371).

### Improved

- Reduce frontend hot-path allocations (#361).

### Fixed

- Gate releases on Nix build (#375).
- Keep historical container restarts below active incidents (#368).
- Preserve resource table sorting through grouping (#374).
- Resource details accessibility targets (#366).
- Global resource search coverage (#359).

## 0.10.8 - 2026-08-16
### Added

- Add Nix packaging (#358).

### Fixed

- Namespace resource-kind navigation scope (#357).
- Scope cluster kind navigation (#356).

## 0.10.7 - 2026-08-14
### Fixed

- Refresh fallback kubeconfig source keys.
- Merge default kubeconfig with added paths.

## 0.10.6 - 2026-08-12
### Fixed

- Use session keyring for E2E.
- Retry transient asset downloads.
- Restore release validation paths.
- Bootstrap Linux keyring for E2E.

## 0.10.5 - 2026-08-05
### Added

- Add five-minute, single-use Argo operation sessions that survive an app restart during their lifetime and revalidate exact scope, Application identity, credentials, authorization, and transport before execution (#303).
- Add private Argo tunnel UI (#312).
- Add private Argo transport core (#311).
- Add ownership evidence (#302).
- Deepen Argo inspection (#301).
- Add workspace Argo policy (#300).

### Improved

- Deepen finite-read lifecycle (#299).

### Fixed

- Prioritize focused inventory resources (#315).
- Make Argo state live (#310).
- Use official TypeScript 6 package (#309).

## 0.10.4 - 2026-07-30
### Improved

- Moved Argo CD connection management to Settings and automatically selected a healthy profile for the active workspace (#294).
- Published user-first Wiki documentation (#293).

### Fixed

- Scoped saved Argo CD profiles and selections to the active workspace (#294).
- Fixed Argo CD connection switches overflowing their settings pane (#294).

## 0.10.3 - 2026-07-30
### Added

- Added an Argo application details briefing (#290).

## 0.10.2 - 2026-07-30
### Added

- Added Argo CD application inspection and operations through guarded Kubernetes and connected transports (#271).
- Added transient individual Secret-key reveal while keeping credentials and connected Argo payloads backend-protected (#271).
- Added an RBAC security cockpit with observed-grant provenance and exact permission verification (#257).
- Added an Argo resource workspace.

### Improved

- Validated releases against a production-shaped Kind lab (#272).
- Shared resource scope selection across navigation surfaces (#270).
- Improved the resource kind selector (#269).
- Expanded frontend CodSpeed coverage (#266).
- Reworked Kubernetes read seams (#258).
- Sped up topology and lazy-loaded heavy surfaces (#252).
- Reduced frontend memory retention (#251).
- Sped up frontend resource search (#250).

### Fixed

- Kept release E2E focused on the app's current-log contract (#287).
- Used supported YAML encoding in the release E2E command contract (#285).
- Resolved Argo review findings.
- Declared the actual Rust MSRV.
- Unblocked dependency audit checks (#280).
- Loaded the YAML pane eagerly (#274).
- Fixed overlay stacking across floating surfaces (#253).

## 0.10.1 - 2026-07-30 (unpublished)
### Release

- Release gates stopped before installer builds; superseded by `0.10.2`.

## 0.10.0 - 2026-07-29 (unpublished)
### Release

- Release gates stopped before installer builds; superseded by `0.10.1`.

## 0.9.1 - 2026-07-17
### Fixed

- Fixed popover stacking and resource group labels (#242).

## 0.9.0 - 2026-07-15
### Added

- Added guarded scaling for Deployments and StatefulSets, rollout restart for Deployments, StatefulSets, and DaemonSets, and exact deletion for Pods and ConfigMaps. Each operation uses typed targets, a dry-run preview, and explicit confirmation (#233).
- Added Deployment revision history backed by owned ReplicaSets, including side-by-side pod-template comparison (#232).
- Added pinned resources and recent namespace, application, and resource entry points while keeping persisted workspace state identity-only (#234).

### Improved

- Reorganized Workspace Overview around health, operations, and return-to-work entry points, and rebuilt Resources as a responsive GitOps-aware workbench (#237).
- Made the workspace shell usable at narrow desktop and mobile widths with drawer navigation, bounded content, and a full-width resource detail overlay (#231).
- Redesigned GitOps with provider-aware summary counts, a persisted Cards/List preference, responsive fixed-height cards, and a dense aligned list (#238).

### Fixed

- Cancelled in-flight Kubernetes queries and backend work before workspace or context changes, preventing stale results from the previous scope and coalescing rapid transitions to the newest destination (#236).
- Repaired automated releases by validating versioned macOS updater assets and explicitly dispatching the release workflow after tag creation (#228).

## 0.8.0 - 2026-07-11
### Added

- Added shared workspaces and aggregated workload logs (#209).

### Improved

- Moved RBAC surface ownership.
- Deepened the Helm view boundary.
- Moved Helm surface ownership.
- Tightened GitOps feature seams.
- Moved GitOps surface ownership.
- Used public feature imports.
- Moved Incident surface ownership.
- Moved live session surface ownership.
- Deepened the pod exec lifecycle.
- Deepened the port-forward lifecycle.
- Routed path state through navigation intents.
- Kept navigation state atomic.
- Centralized workspace navigation.
- Unified Argo summary projections.
- Deepened the topology interface.
- Consolidated topology transformation.
- Improved topology node kind and health hierarchy.
- Prewarmed CRDs for faster topology.

### Fixed

- Synchronized Incident filter state.
- Reset live sessions per workspace.
- Preserved successful pod exec starts.
- Failed closed when restoring port forwards.
- Preserved guarded port-forward starts.
- Addressed CRD prewarm review feedback.

## 0.7.1 - 2026-06-30
### Fixed

- Removed the leftover Svelte launcher badge, added space around the workspace view, and raised the minimum desktop window size so launcher controls are not cramped.

## 0.7.0 - 2026-06-30

### Added

- Added the Svelte app shell as the shipped frontend, including workspace, resource browser, resource detail, YAML, events, logs, topology, GitOps, Helm, RBAC, incident, live-session, settings, app update, and usage surfaces.
- Added browser development mock mode so the Svelte frontend can run in a normal browser with fake Tauri responses for UI inspection, DevTools, and browser automation.
- Added release diagnostics and cancellable load reporting for local frontend/backend latency investigation.
- Added CodSpeed and focused frontend hot-path benchmarks for resource tables, sidebar trees, topology, and YAML diffs.

### Improved

- Removed the previous React runtime, fallback toggle, shadcn React primitives, and obsolete frontend source after the Svelte cutover.
- Improved GitOps resource grouping so controller, batch, and child resources appear under the expected owner chains.
- Reduced owner-inheritance work in large resource tables by avoiding unresolved owner-chain scans and limiting inheritance work to displayed rows.
- Refreshed development tooling, Svelte Doctor verification, dependency update automation, and GitHub Actions release runners.

### Fixed

- Fixed resource-view routing regressions and aligned GitOps route expectations.
- Fixed dynamic Secret redaction so secret data stays protected in dynamic resource-detail flows.
- Fixed release tag validation so release tags must match the version on `origin/main`.
- Fixed Rust dependency bumps that exceeded supported MSRV constraints.
- Hid root certificate authority noise from ownership topology.

## 0.6.7 - 2026-06-15
### Improved

- Memoized ownership-map flow props.
- Enabled the frontend compiler experiment.
- Modeled inspector selection as a union.

### Fixed

- Fixed resource table state defaults.
- Addressed CI PR review feedback.
- Added a Svelte Doctor CI gate.
- Stabilized resource table columns.
- Made list ownership GitOps-only.
- Kept the port-forward accept loop resilient.
- Restored YAML field whitespace matching.
- Guarded app rendering and query retries.
- Showed Argo app tracked namespaces (#147).

## 0.6.6 - 2026-06-13

### Added

- Added Kubernetes API-first Flux inspection across Source, Kustomize, Helm, Notification, and Image Automation CRDs, with detection, list, and detail commands plus provider-specific GitOps views (#142).
- Added ADR 0007 to keep GitOps providers Kubernetes-API-first and inspection-only by default before any sync, reconcile, rollback, CLI, or Git-writing workflows ship (#142).

### Improved

- Renamed the Argo CD navigation surface to GitOps while preserving existing Argo CD command names, saved filters, and route compatibility (#142).
- Added GitOps ownership metadata and resource filtering for Argo CD Applications, Flux Kustomizations, and Flux HelmReleases while preserving legacy Argo and Helm metadata (#142).
- Improved resource health and diagnostic detail coverage with shared backend health helpers, ingress status summarization, and structured frontend diagnostic lists (#142).

### Release

- Prepared KubeCove v0.6.6 beta release metadata across the frontend, Tauri, and Rust package manifests.

## 0.6.5 - 2026-06-10

### Added

- Added a global command palette opened with Command+K on macOS and Ctrl+K on Windows/Linux. It searches navigation targets, namespaces, and cached resources, then jumps directly into the matching workspace view (#137).
- Redesigned Settings around searchable sections, clearer navigation, and denser controls for repeat configuration work (#136).

### Improved

- Made the resource table easier to scan in large scopes with sticky headers, sticky Argo/kind group rows, smarter auto-hidden columns, Ready chips, and a tighter empty state (#140).
- Improved log reading with a line filter, compact time-only timestamps, line wrapping by default, and a match count while preserving full timestamp details on hover (#139).
- Added a YAML copy action with transient confirmation in the resource-detail YAML tab (#139).
- Reworked status presentation across Helm, Pods, stat cards, Argo CD details, and the Incident Cockpit so health and sync signals are more consistent and less noisy (#138).

### Release

- Prepared KubeCove v0.6.5 beta release metadata across the frontend, Tauri, and Rust package manifests.

## 0.6.4 - 2026-06-09

### Improved

- Reused Kubernetes API clients across backend commands per kubeconfig source and cluster context, removing repeated kubeconfig reads, TLS setup, and cold connections from every resource, metrics, and session call. On-disk kubeconfig changes, such as cloud CLI credential refresh, still invalidate the cached client automatically.
- Kept the previous resource table, topology map, and metrics visible while a changed namespace or kind scope loads instead of flashing a loading skeleton on every scope switch.

### Fixed

- Fixed ownership-map node cards rendering blank, with missing kind, health, metrics, and age badges, while a node was selected on macOS and Linux WebKit webviews. The selection glow now fades in via a finite transition instead of an infinite animation that WebKit rasterized blank.
- Fixed Svelte Doctor frontend errors across live session, resource detail, workspace, and resource list views.
- Fixed Rust lint verification on macOS and Linux hosts by marking Windows-only WebView2 detection helpers as compiled-everywhere shared-test code instead of platform-dead code.

### Release

- Prepared KubeCove v0.6.4 beta release metadata across the frontend, Tauri, and Rust package manifests.
- Documented cross-platform rules in the agent guide: release targets, webview engines per platform, and CSS animation constraints for WebKit.

## 0.6.3 - 2026-06-09

### Added

- Added a persisted resource-map panel preference so workspaces remember the table/map layout between sessions.
- Added a collapsed rail state for the resource-map surface so operators can keep topology available without crowding the resource table.

### Fixed

- Fixed the Svelte Doctor full-scan flag used by CI verification.

### Release

- Prepared KubeCove v0.6.3 beta release metadata across the frontend, Tauri, and Rust package manifests.

## 0.6.2 - 2026-06-09

### Improved

- Hardened the resource workspace for large and busy scopes by splitting the app shell, keeping resource views responsive, and tightening topology/table state handling.
- Enforced strict Rust Clippy linting across the backend verification baseline.

### Fixed

- Fixed the Svelte Doctor CI gate and shared kubeconfig Tauri helper paths used by resource views.

### Release

- Prepared KubeCove v0.6.2 beta release metadata across the frontend, Tauri, and Rust package manifests.

## 0.6.1 - 2026-06-08

### Added

- Added a guarded YAML apply force-conflicts option with global settings and a selected-resource override for field-ownership conflict retries.

### Fixed

- Fixed release tag identity handling in the tag workflow.
- Fixed macOS release asset checks so release validation matches the published artifact names.

### Release

- Prepared KubeCove v0.6.1 beta release metadata across the frontend, Tauri, and Rust package manifests.

## 0.6.0 - 2026-06-08

### Added

- Added kubeconfig source tracking so commands and live-session cleanup can respond to workspace and kubeconfig scope changes.
- Added release automation for preparing release PRs, tagging releases, yanking releases, and generating release notes from the changelog.

### Improved

- Strengthened frontend checks around kubeconfig flows, settings, and live-session helpers.
- Added release tests and documentation for the beta release workflow.

### Fixed

- Fixed live-session workspace cleanup so port-forward and exec sessions outside the active workspace or kubeconfig source scope are stopped consistently.
- Fixed live-session kubeconfig source build issues and aligned related helper typings and port-forward action expectations.
- Fixed and then reverted the release PR token change after workflow behavior proved unsafe for the release path.

### Release

- Prepared KubeCove v0.6.0 beta release metadata across the frontend, Tauri, and Rust package manifests.

## 0.5.0 - 2026-06-08

### Added

- Added guarded selected-resource YAML apply with apply-friendly YAML, server-side dry-run, diff review, Secret apply protection, and explicit final confirmation.
- Added Helm reconciliation so release details compare decoded Helm intent with live cluster resources.
- Added ADR 0006 for the selected-resource YAML apply guardrail contract.

### Improved

- Improved the YAML edit flow so apply preparation and refresh behavior stay aligned with the selected resource.
- Improved ownership-topology selection with animated flow paths that respect reduced-motion preferences.
- Tightened WebView process-tree detection for local browser/process tooling.

### Release

- Prepared KubeCove v0.5.0 beta release metadata across the frontend, Tauri, and Rust package manifests.

## 0.4.3 - 2026-06-06

### Improved

- Tightened the resource-browser shortcut path so overview Resources opens the saved workspace scope directly.
- Made sidebar chevron clicks select the same node they expand, reducing split behavior between row labels and disclosure controls.
- Added release smoke guidance for Windows foregrounding and guarded Pod exec.

### Release

- Prepared KubeCove v0.4.3 beta release metadata across the frontend, Tauri, and Rust package manifests.

## 0.4.2 - 2026-06-04

### Added

- Added guarded Pod exec sessions with exact-Pod targeting, typed Tauri commands, confirmation guardrails, terminal UI, and lifecycle cleanup.
- Added agent-facing domain, issue-tracker, and triage-label docs for more consistent project automation.

### Fixed

- Kept saved port-forward presets available across namespace filter changes when the workspace context still matches.

### Release

- Prepared KubeCove v0.4.2 beta release metadata across the frontend, Tauri, and Rust package manifests.

## 0.4.1 - 2026-06-01

### Improved

- Kept Service port-forward sessions connected by re-resolving ready backing Pods when local connections reconnect or sessions restart.
- Fit ownership-topology paths into view more reliably after selecting related resources.
- Added clearer topology health badge colors.
- Improved GitHub Actions dependency caching for CI and release builds.

### Release

- Prepared KubeCove v0.4.1 beta release metadata across the frontend, Tauri, and Rust package manifests.

## 0.4.0 - 2026-06-01

### Added

- Added reproducible frontend and resource-scope performance benchmarks for sidebar expansion, topology selection, indexed search, and cache retention.

### Improved

- Reduced retained sidebar-tree objects by lazily building namespace children only when a namespace is expanded.
- Reused topology layout and selection indexes so selecting resources no longer rebuilds the whole flow graph on every click.
- Indexed table search text once per resource refresh instead of rebuilding searchable fields for every search pass.
- Bounded backend ready-cache retention and kept namespace-scoped reads and watches namespace-scoped for limited-RBAC users.

### Fixed

- Fixed standalone topology bucket dimming when selected paths include owned resources of the same kind.
- Fixed live-store cache trimming so loading entries do not force eviction below the intended ready-entry budget.
- Removed stale namespace-coalescing benchmark claims after preserving namespace-scoped Kubernetes access for RBAC safety.

### Release

- Prepared KubeCove v0.4.0 beta release metadata across the frontend, Tauri, and Rust package manifests.

## 0.3.0 - 2026-05-26

### Added

- Added read-only Helm release views with release summaries, detail panels, and related Kubernetes resource context.
- Added read-only RBAC security inspection for namespace access, roles, bindings, service accounts, and risk summaries.
- Added optional read-only resource metrics when cluster metrics APIs are available.
- Added network-flow topology and incident-triage timelines for faster troubleshooting.
- Added workspace cluster groups for organizing local multi-cluster scopes.

### Improved

- Made resource filters selectable so active context, namespace, and kind scope are easier to adjust while browsing.
- Improved release smoke-test documentation and updater release-channel gating.

### Release

- Prepared KubeCove v0.3.0 beta release metadata across the frontend, Tauri, and Rust package manifests.

## 0.2.1 - 2026-05-21

### Release

- Prepared KubeCove v0.2.1 beta release metadata across the frontend, Tauri, and Rust package manifests.

## 0.2.0 - 2026-05-20

### Added

- Added an ownership topology map for browsing workload and service relationships next to the resource table.
- Added incident-focused resource-detail summaries for unhealthy resources, warning events, restart signals, and quick workspace shortcuts.
- Added release-readiness improvements, including a usage footer and stronger release version validation.

### Improved

- Shared Kubernetes resource fetches across live views so tables, topology, and workspace summaries can reuse fresher backend state.
- Improved topology map routing, node presentation, resize handling, and panning boundaries.
- Kept table, topology map, and detail selection better synchronized during incident inspection.
- Refreshed the release toolchain and published current macOS, Windows, and Linux beta installer assets.

### Fixed

- Fixed stale live-store entries, namespace-scoped live fetches, and final load handling for watch-backed resource updates.
- Fixed ownership-map viewport observer behavior after layout changes.
- Stabilized the current frontend and Rust verification baseline.

### Release

- Added AGPL-3.0-or-later license metadata.
- Published KubeCove v0.2.0 as the latest beta release.

## 0.1.0 - 2026-05-18

### Added

- Published the first KubeCove beta with a local read-only Kubernetes browser.
- Added Rust-side Tauri commands for kube context discovery, namespace listing, resource listing, resource YAML, and resource details.
- Added the core frontend workspace shell with context selection, namespace filtering, resource tables, and read-only YAML/details panels.
- Added Argo CD and Helm metadata detection, owner-reference summaries, resource search, status chips, age formatting, and persisted dashboard state.
- Added Kubernetes API discovery-backed resource coverage and dynamic resource listing.
- Added saved workspace launcher flows for creating, opening, editing, deleting, and restoring workspace scopes.

### Improved

- Refined the KubeCove brand, logo, UI surfaces, settings, resource timestamps, and detail timelines.
- Split backend and frontend resource modules to keep the codebase easier to review and extend.
- Added repository handbook guidance, file-size guardrails, pre-commit checks, and release automation scripts.

### Fixed

- Fixed restart signal handling, stale Argo detection, unsupported-kind feedback, workspace namespace error handling, and sidebar regressions.
- Fixed release tag validation so beta releases are created from matching `app-v*` tags and version metadata.

### Release

- Added unsigned beta installer publishing for GitHub Releases.
- Published KubeCove v0.1.0 as the initial public beta release.
