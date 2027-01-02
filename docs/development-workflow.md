# Development Workflow

## Package Manager

Use Bun for frontend dependencies and scripts, at the version CI pins. Dependency versions belong in lockfiles and manifests, not in this guide.

```sh
bun install
bun run dev
bun run typecheck
bun run test
bun run docs:check
bun run check
```

`bun run test` runs every test file in four worker processes. Its per-test limit is 20 s instead of Bun's 5 s, because four workers on a CI runner roughly double the time of tests that start subprocesses. For one file or a filter, run `bun test <path>`.

## Git hooks

After installing dependencies, run `git config --local core.hooksPath .githooks` from the repository root to enable the [pre-commit checks](../.githooks/pre-commit) in this clone.
This replaces any existing repository hook path. If you already use custom hooks, integrate the project checks into your existing setup instead.

## TypeScript and Svelte checks

`typecheck` and `typecheck:bench` use tsrs. `svelte:check` uses `svelte-check-native` for Svelte transformation and tsrs for type checking. TypeScript 6 and the official `svelte-check` package are not installed.

Every supported platform uses the published tsrs binary for its platform. `TSRS_BINARY` selects another existing binary, and is required on a platform without a published one.

`scripts/svelte-check.mjs` combines native diagnostics with CSS validation from `vscode-css-languageservice`. It uses the native compiler's file graph to cover the same components and preserve source positions. Svelte's compiler bridge preserves accessibility and unused-selector warnings. The wrapper supports `--workspace`, `--tsconfig`, `--fail-on-warnings`, and `--output human-verbose|machine-verbose`. Watch mode is not supported. `TSGO_BIN` is set automatically from the selected tsrs binary.

After upgrading either checker, run `bun run test:svelte` plus the project TypeScript and Svelte checks. The integration regression exercises component type and prop errors, original source positions, accessibility and CSS warnings, scriptless components, component deletion, warning exit status, and compiler-process failure.

## Linux native dependencies

See the [GPUI development prerequisites](../rust/gpui/README.md) and the
[Linux CI dependency setup](../.github/actions/setup-linux-native-deps/action.yml)
for native builds. The Svelte development server needs Bun and a browser.

On small Linux VMs, Oxlint's JavaScript-plugin allocator can fail to reserve its
large aligned block ([upstream issue #20331](https://github.com/oxc-project/oxc/issues/20331)).
`lint:anti-slop` retries only that specific crash with jemalloc preloaded into the
linter process. It preserves all rules and the retry's exit status; the app and
profiler do not inherit the allocator. Install `libjemalloc2` on Debian/Ubuntu,
or extract the distribution package without root:

```sh
mkdir -p .e2e/tools/allocator
(cd .e2e/tools/allocator && apt-get download libjemalloc2 && dpkg-deb -x libjemalloc2_*.deb root)
bun run lint:anti-slop
```

## Rust workspace checks

The shared Rust workspace contains private backend crates under `rust/crates/`. Use `bun run rust:test`, `bun run rust:check` and `bun run rust:lint` for workspace-wide checks.

The shared workspace keeps file and line numbers in development builds and omits
debug information in test builds. Set `CARGO_PROFILE_DEV_DEBUG=2` or
`CARGO_PROFILE_TEST_DEBUG=2` for a debugger session that needs local variables.
Debug assertions and overflow checks stay enabled.

For local Linux x86-64 builds through mbx, each Cargo workspace reads its own
ignored `.mbx.toml` in `rust/`, `rust/gpui/` or `rust/server/`. The following
configuration uses Wild for development and tests. It leaves release builds
alone. mbx downloads the pinned version on first use. To use the usual linker
for one command, prefix it with `MBX_LINKER=system`.

```toml
[linker.profiles.dev]
x86_64-unknown-linux-gnu = "wild@0.11.0"

[linker.profiles.test]
x86_64-unknown-linux-gnu = "wild@0.11.0"
```

`bun run rust:fmt` checks formatting across the shared, GPUI, and headless server
workspaces. Fix drift with `cargo fmt --all --manifest-path <workspace>/Cargo.toml`.

```sh
cargo test --locked --workspace --manifest-path rust/Cargo.toml
cargo check --locked --workspace --manifest-path rust/Cargo.toml
cargo clippy --locked --workspace --manifest-path rust/Cargo.toml --all-targets --all-features -- -D warnings
```

The workspace builds the shared `kubecove_lib` library. Build and test the GPUI desktop client and headless server from their own manifests. See [the crate map](../rust/crates/README.md).

## GPUI native client development

The native client is a separate Cargo workspace under `rust/gpui/`. It uses GPUI Kit and calls the shared backend directly. See [ADR 0029](decisions/0029-gpui-native-client-and-feature-parity.md) and the [native client guide](../rust/gpui/README.md).

```sh
cargo run --locked --manifest-path rust/gpui/Cargo.toml
cargo check --locked --manifest-path rust/gpui/Cargo.toml
cargo clippy --locked --manifest-path rust/gpui/Cargo.toml --all-targets -- -D warnings
bun run e2e:parity
```

The parity command exercises both production interfaces with controlled backend responses using the same [acceptance scenarios](../e2e/parity/scenarios/) and exported browser-mock data. It retains reports and available screenshots under `e2e/artifacts/`. This proves UI integration, separate from packaged-window and real Kubernetes checks. Pull requests select scenarios using the newest successful main coverage map and start jobs for that selection. Unavailable or untrusted selection runs the full suite. `Parity result` states the selected count and reason, then validates those exact scenarios on both drivers. Main still runs every scenario with coverage after each merge (`.github/workflows/parity.yml`). A scenario missed by PR selection is caught on main. See [change-based selection](../e2e/parity/README.md#change-based-selection) for fallback rules and the job graph. Use `PARITY_PREFIX` locally for the areas you change. Unsupported native areas remain listed in the parity guide.

Changes to Rust files compiled by the parity binary select the full suite. Execution coverage cannot capture how attributes, private imports, types and macros affect descendant modules. Frontend changes retain line and component coverage selection.

When a user-level Cargo configuration sets a shared build directory, override both `CARGO_TARGET_DIR` and `CARGO_BUILD_BUILD_DIR` for isolated builds. The target directory alone does not override Cargo's intermediate build directory.

Development builds keep line tables for `kubecove-gpui` and `kubecove`, so their backtraces show file and line but a debugger cannot print local variables. Other crates, including those under `rust/crates/`, have no debug info. For a debugger session, ask for full debug info and add a `--config` for each other crate you step into, such as `kubecove-live`:

```sh
cargo run --locked --manifest-path rust/gpui/Cargo.toml --config 'profile.dev.debug="full"' --config 'profile.dev.package.kubecove.debug="full"' --config 'profile.dev.package.kubecove-live.debug="full"'
```

## Helm engine

Helm installs, upgrades and rollbacks need the `helm-engine` sidecar. Everything else works without it. With Go installed, build it for this machine:

```sh
node scripts/helm-engine.mjs
```

Debug builds find it in `rust/bin/`. For a local release build, set `KUBECOVE_HELM_ENGINE` to its path. `cargo test -- --ignored the_bundled_engine` checks the Rust side against the built sidecar.

### Update the Helm engine

Do this after any change in `tools/helm-engine/`, including a new Helm version or Go toolchain. A digest covers the whole binary, so a comment-only change can alter it too.

1. For new modules, run this in `tools/helm-engine/`. Take the `k8s.io` versions that the Helm release itself requires. For a new toolchain, change the `toolchain` line of `go.mod` and the `golang` image and digest in the `Dockerfile` together.

   ```sh
   go get helm.sh/helm/v4@<version> k8s.io/client-go@<version> k8s.io/apimachinery@<version>
   go mod tidy
   go vet ./...
   go test ./...
   ```

2. From the repository root, rewrite `rust/bin/helm-engine.sha256` and `tools/helm-engine/LICENSES.txt`:

   ```sh
   node scripts/helm-engine.mjs --update
   ```

3. If `go.sum` changed, set `vendorHash` in `nix/helm-engine.nix` to `lib.fakeHash` and run the build. It fails and prints the new hash after `got:`. Put that hash in the file and run the build again:

   ```sh
   nix-build -A helm-engine --no-out-link
   ```

4. For a new Helm version, render a few public charts with the official `helm template` of that version and with the helper, and compare the objects. Only random values may differ. Update the version in [ADR 0050](decisions/0050-helm-release-management.md).

The script ignores local Go settings, and Go downloads the pinned toolchain if another one is installed. CI runs the tests and `node scripts/helm-engine.mjs --check` when these files change. It does not build Nix on pull requests, so step 3 is verified only after the merge unless you run it.

## Headless Server Development

The server is a separate Rust binary under `rust/server` and uses the shared backend. Build the browser runtime before compiling the server so the binary embeds the generated `dist/` assets:

```sh
KUBECOVE_PUBLIC_RUNTIME=web bun --bun vite build
cargo build --locked --release --manifest-path rust/server/Cargo.toml
```

The headless build does not require Tauri, a webview, or Linux desktop GUI development packages. Its supported release targets are Linux x64 and Linux arm64. It also builds from source on macOS, but releases do not publish macOS server archives. The release workflow builds and archives each target separately.

For an API-only server, run `cargo build --locked --release --no-default-features --manifest-path rust/server/Cargo.toml`. This disables the default `web-ui` feature and needs neither Bun nor `dist/`. Run server tests and Clippy with `--no-default-features` to check this variant. The release workflow also builds and smoke-tests the full and slim Linux x64 container images, then publishes those tested artifacts to GHCR after the release gates pass. See [the container guide](../deploy/README.md) for targets and version tags.

Run isolated server checks with `cargo test --locked --manifest-path rust/server/Cargo.toml` and `cargo clippy --locked --manifest-path rust/server/Cargo.toml --all-targets -- -D warnings`. The server verification contract and runtime E2E evidence are maintained separately from this packaging guide; building or testing the binary alone does not prove browser or desktop remote E2E behavior. See [the remote-host operations guide](wiki/Remote-Server.md) for listener, SSH, token, and data-directory use.

## Browser Dev Mock Mode

`bun run dev` starts Vite on Bun at `http://localhost:1430`. The browser runs Svelte with typed mock responses for frontend inspection and automation. It uses fixture data and never reads a kubeconfig or reaches a cluster.

To drive a feature in mock mode and keep evidence, follow the [`verify-kubecove` skill](../.agents/skills/verify-kubecove/SKILL.md). It runs Vite on a free loopback port with headless Chrome, so it never touches a server on port 1430.

For an optional Playwright smoke check against Obscura, install the rendering-enabled binary from the [Obscura releases](https://github.com/h4ckf0r0day/obscura/releases) and make `obscura` available on PATH. Start Obscura and Vite in separate terminals, then run the check:

```sh
obscura serve --port 9223 --allow-private-network
bun run dev
bun run e2e:obscura
```

The command uses Playwright's `chromium.connectOverCDP` to drive Obscura. It checks the rendered workspace form, mock context, and text input. It writes `page.txt` and `result.json` to a new ignored directory under `e2e/artifacts/`. Set `OBSCURA_CDP_URL` if Obscura runs on another local port. Port 9223 avoids KubeCove's development CDP port. This checks only the browser mock frontend. Use the WDIO suites below for desktop and Kubernetes behavior.

## Deterministic E2E and Kind Lab

Validation runs on main replace older work when the current commit covers it.
The `Cancel obsolete CI` workflow cancels superseded main runs, validation for closed pull requests, and
manual validation on deleted branches. It reconciles on main pushes, PR closure,
branch deletion and validation startup/completion, including reruns. Non-PR concurrency groups
include the commit SHA so a late rerun of an old commit cannot cancel current
validation, including manual feature-branch runs. Before cancelling an older main run, cleanup requires a
pending, running or successful current-main run of the same workflow and E2E mode.
Parity and CodSpeed run every job on main once their path filters let a push through,
so that run alone replaces an older one, including shards that wait for its build. CI, E2E, tsrs and
server packaging select jobs by what changed, so the current run must also select every job
the older one did, with each pending, running or successful. CI's Nix job appears
only after the matrix finishes, so the `Select Nix build` step of `Detect CI changes`
reports the Nix selection earlier. A path filter or change selection that omits work
preserves its latest relevant run. Release and publishing workflows stay outside
this cleanup. On main, `paths-ignore` skips Parity, CodSpeed and E2E for paths they never
read, such as Nix files and other workflows. Do not add a path to the Parity list that
selects the full suite in `e2e/parity/changed-scenarios.ts`: every later pull request would
run all of it until main records a new map. Dispatches whose head name also names an existing tag are retained
because the API does not distinguish that ambiguous ref.

Run `node --test scripts/ci-cancel-obsolete.test.mjs` for the cancellation policy.
API lookup failures retain uncertain runs. The cleanup can also be dispatched
manually from Actions to reconcile existing queued work.

GitHub sometimes finds no hosted macOS runner for the nightly desktop smoke and fails the run.
The `Retry unassigned E2E job` workflow reruns that job, for up to three attempts in total,
unless another full E2E run of the same commit is active.
It never reruns a job that started, so test failures stay red. Run
`node --test scripts/ci-retry-unassigned.test.mjs` for the retry policy.

Use fast E2E while changing frontend behavior:

```sh
bun run e2e:fast
```

It starts Vite on Bun, runs the Playwright/Obscura smoke check, then runs the existing Chrome/WDIO scenarios with typed development-browser mocks. The runner downloads a checksum-verified Obscura release and stops only the Obscura process it started. Port 9223 must be free. Each run writes its result, Obscura server log, smoke results, and WDIO reports under a new `e2e/artifacts/fast-<run-id>/` directory. Startup failures also write a result artifact. It neither builds Rust nor contacts Kubernetes.

For resource-view setup, use the overview header's `Open resources` button. Its
`Resources` shortcut sits below asynchronously loaded overview content and can move
between pointerdown and click. The controlled regression runs with
`bun run e2e:fast -- --spec e2e/specs/fast/resource-navigation.e2e.ts`.

For API server compatibility, follow the [per-user access test instructions](../e2e/per-user-access/README.md). For browser, server and cluster behavior, use real E2E. The default is Kubernetes 1.36. Use `--kubernetes` to select another pinned image. The local runner retains 1.34 and 1.35 for reproducing issues outside the [required Kind matrix](decisions/0011-rolling-kubernetes-support.md).

The [Kubernetes versions workflow](../.github/workflows/kubernetes-versions.yml) runs daily at 05:37 UTC or manually on `main`. To preview the same updates locally, run `bun scripts/kubernetes-versions.mjs` and inspect the diff. The workflow uses the release automation secret `NIX_LOCK_REFRESH_TOKEN` to open a signed PR only when [version pins](../e2e/kubernetes-versions.json) change.

The creating run waits up to 90 minutes for all checks, including every Kind target. It stops if checks fail, the PR becomes a draft or it detects a changed head or base. Review the existing PR manually or close it to let the next refresh start over. The workflow never takes over another PR or removes a supported minor.

GitHub [pins the PR head during the merge](https://docs.github.com/en/rest/pulls/pulls#merge-a-pull-request). The workflow reads `main` immediately before merging. If another change lands during the merge itself, the workflow reports the unexpected parent after the merge. Check the build on `main` in that case.

```sh
bun run e2e:real -- --provider auto
bun run e2e:real -- --keep
bun run e2e:cleanup -- --run-id <id>
```

The runner downloads checksum-verified tools and assets, creates one uniquely named Kind cluster, builds the server with the embedded Svelte UI, and runs Chrome WDIO against it. The lab installs real Cilium, Git, Argo CD, Helm, and tenant fixtures.

The runner gathers allowlisted, redacted diagnostics, then deletes only its own cluster on success, failure, SIGINT, or SIGTERM. A local `--keep` preserves that run for inspection and is rejected in CI. Cleanup requires the recorded run ID. It never deletes by prefix or reads the user kubeconfig.

The recovery specs change delivery state on purpose, so they need an extended lab:

```sh
bun run e2e:real -- --recovery-lab
bun run e2e:real -- --recovery-lab --spec recovery-argo
```

`--recovery-lab` adds the pinned Flux source, kustomize and helm controllers, fetch-only HTTP access to the lab's Git server, and a second namespace for Argo CD Applications. Each spec commits to its own `lab-` branch and deletes only objects that carry the `kubecove.io/e2e-owner` label of its run. Specs for proposed operations skip when the server does not have them. CI does not run this lab.

Plans, Node drains, debug containers and container file transfers need a lab with several Nodes:

```sh
bun run e2e:nodes
bun run e2e:nodes --spec node-drain
```

The script sets `KUBECOVE_E2E_LAB=nodes`, which gives the runner one control plane and two workers with Cilium and nothing else. It accepts the options of `e2e:real`, except `--recovery-lab`. Ownership, diagnostics, `--keep` and cleanup are the same. The drain specs read the API server's eviction count, so do not drain or evict in a kept cluster while they run. CI does not run this lab.
Specs that need a metrics, cost, chart or multi-tenant source each have a fixture that is off by default:

```sh
bun run e2e:real -- --fixtures metrics,cost
bun run e2e:real -- --fixtures helm --spec helm-release
```

| Fixture | Adds to the cluster | Memory request / limit | Specs |
| --- | --- | --- | --- |
| `metrics` | Prometheus with recorded samples, the fixture server | 112 / 448 MiB | `metric-history` |
| `cost` | The fixture server with recorded OpenCost answers | 48 / 192 MiB | `workload-cost` |
| `cost-live` | OpenCost from its pinned chart and a Prometheus that scrapes the lab | 151 / 896 MiB | `workload-cost` |
| `helm` | The fixture server as chart repository for Flux and Argo CD, the recovery lab | 48 / 192 MiB and Flux | `helm-release` |
| `gitops` | The recovery lab | Flux only | `gitops-definitions`, `gitops-admin` |

`metrics`, `cost` and `helm` share one fixture server. The recorded data has a known gap, a second cluster and a missing price, so a spec can tell missing data from zero. For `helm`, the runner also builds the [Helm engine](#helm-engine), which needs Go. A KubeCove server refuses chart sources on loopback, so the spec picks chart files instead. The Rust tests in `rust/crates/gitops/src/commands/helm/charts/tests/` cover downloads. A fixture runs only its own specs. Add `--recovery-lab` to run the recovery specs too.

The generated E2E kubeconfig contains only dedicated contexts. Startup rejects non-absolute paths, unexpected contexts, non-loopback API servers, cluster mismatches, persisted sources, and fallback to the user default kubeconfig. Artifacts never include raw kubeconfig, tokens, keys, or certificate data.

For manual development against the same fixtures:

```sh
bun run dev:kind
bun run dev:kind:down
bun run e2e:desktop-smoke
```

The desktop smoke starts an isolated server and GPUI client with a synthetic kubeconfig. It drives the client through its test-only MCP endpoint and writes artifacts under `e2e/artifacts/desktop-<run-id>/`.

`dev:kind` uses a cluster name derived from the checkout. It launches a server and signs in to the embedded UI in headless Chromium. The cluster stays until `dev:kind:down`. The browser profile is removed on exit.

See [ADR 0011](decisions/0011-rolling-kubernetes-support.md), [ADR 0012](decisions/0012-production-shaped-e2e-lab.md), and [ADR 0035](decisions/0035-gpui-e2e-flavor-and-agent-automation.md).

## CI caching

CI uses standard GitHub-hosted Ubuntu runners. The main CI workflow uses
[Mr Boxington](https://mr-boxington.jdx.dev/github-action) for Rust tests, Clippy,
and headless server builds. The action and mbx version are pinned in the workflow.
Each task has its own cache and an explicit Cargo workspace, covering
`rust`, `rust/server` and `rust/gpui`. The Parity and CodSpeed
workflows cache their Rust builds the same way.

CI uses the action's `objects` payload with one isolated store per job.
Cargo 1.100 moved unit state under `build/<package>/<hash>/`; the pinned action's
`target` payload scanner skips that subtree and refuses to save it. Object
export/import avoids that scanner. The post step cleans the consumed target before
exporting the completed commands' compiler objects, then removes its isolated
store before uploading the bundle. The cache keys share no prefix with the earlier
target snapshots, so enabling clean-before-export never imports one, as required by
[the upstream migration caveat](https://github.com/jdx/mr-boxington-action/issues/91).

`scripts/ci-rust-cache-key.mjs` writes each cache key. The key names the compiler
and the Git blob of every tracked file the build reads, including the workflow
file. It leaves out the runner image: GitHub runs two image versions side by side
during a rollout, and a key that followed the image stored every cache twice,
about 14 GB against the 10 GB quota. Caches main still used then went missing,
which fits GitHub's eviction of the least recently used caches. mbx checks each
cached action against its own inputs, including the C compiler and linker, so an
image that changes those causes misses and not a wrong build. Those misses repeat
until an input changes on main. A build whose inputs did not change restores its exact cache,
and the action then skips the export and upload. When every run saved, that step
took 14 to 200 seconds per job, and one pull request run stored 6 GB of the
repository's 10 GB cache quota. A changed build restores the newest cache with
the same compiler and rebuilds what changed. Only default-branch pushes save.
Pull requests restore main's compiler cache and never save compiler bundles: one pull request push that
saved stored about 7 GB, and GitHub evicts the least recently used caches above
the quota, which would remove the caches main keeps for other pull requests.
A save under a new key leaves the previous cache in place, so
`.github/workflows/rust-cache-cleanup.yml` runs after each main run of CI,
CodSpeed, E2E and Parity and deletes every Rust build cache on `main` that has a
newer one of the same name (`scripts/ci-prune-rust-caches.mjs`; without
`--delete` it only lists them). Usage can still pass the quota for the minutes
between a save and the cleanup.
Jobs that share one cache key, such as the CodSpeed Rust shards, let one job save, because the action fails a job whose save loses
GitHub's reservation of the key to another job. The others set GitHub's
`cache-mode: read` on the job, which gives them read-only cache access.
`cache-mode` takes one literal value per job, so the saving CodSpeed shard is the
`rust-saver` job. In `parity.yml` only main's GPUI build saves, and the pull request
build restores that cache because both build the same binary.
Setting `ACTIONS_CACHE_MODE` in a step's `env` does nothing: the runner sets that
variable from the job's `cache-mode`, and only for actions, so a `run` step
cannot read it. The "Set up job" log of every job prints the access it got as
"Cache mode". Selected pull request parity jobs are read-only too,
so their GPUI runs exercise that path before main depends on it.

CI builds set `CARGO_PROFILE_DEV_DEBUG=line-tables-only`. Backtraces keep file
and line, and the compiler output that each job links, caches and restores is
smaller. Builds run through `mbx`, while `cargo tree` remains a direct inspection
command. The Cargo shim also wraps Rust builds launched by Bun.

CI records successful Rust verification separately from compiler objects. Each
matrix entry carries `inputs` for its compiler bundle and `passInputs` for
result reuse. `scripts/ci-rust-cache-key.mjs` computes both keys, using names
`ci-<task>` and `ci-<task>-pass`. Both include `ci.yml` explicitly, the actual
compiler identity and the existing key/wrapper scripts. Compiler-bundle inputs
retain the lists from before pass reuse. Wider pass inputs never refresh a
compiler bundle.

In this table, `shared` means `tests/fixtures/kubernetes scripts/ci-rust-pass.mjs
':(top,glob)*' ':(top,glob).c*/**'`, and `notes` means
`':(exclude,glob)rust/**/*.md'`: no crate reads the Markdown under `rust/`, so
those files select no Rust task and change no key. Under `tests/`, Rust embeds only
the Kubernetes fixtures. Root files cover package, lockfile, environment and toolchain
configuration; the dot-directory pattern covers `.cargo` and `.config` and also
matches the tracked `.claude` tree. Other `.github` files are excluded. The only
GitHub input is the explicit `.github/workflows/ci.yml`: CI currently uses no
local actions or reusable workflows. Introducing one must add its source to pass
inputs, which the workflow regression checks enforce.

| Task | Compiler-bundle inputs | Pass inputs |
| --- | --- | --- |
| rust | `rust :!rust/gpui :!rust/server notes` | Compiler inputs plus `shared` |
| gpui-clippy | `rust :!rust/server notes src/lib/*-workspace.json src/lib/tauri-dev-mock-overview.json src/lib/account-mocks.json` | Compiler inputs plus `shared` |
| gpui-test | `rust :!rust/server notes src/lib/*-workspace.json src/lib/tauri-dev-mock-overview.json src/lib/account-mocks.json` | Compiler inputs plus `shared src e2e/parity/visual` |
| server | `rust :!rust/gpui notes` | Compiler inputs plus `shared src public e2e scripts deploy tests/server-command-contract.test.ts` |

The server's generated `dist/` comes from its audited browser inputs. The
server pass includes the server manifest and lockfile that `cargo tree` reads.
GPUI compiler and pass inputs include the embedded workspace and overview JSON,
and every pass includes the Kubernetes test fixtures. A workflow regression test
checks that every file a crate embeds from outside `rust/` selects, and is keyed
for, each task that compiles it. These wider inputs affect only pass records. The edited workflow
itself changes all four compiler keys once because it was already a build input.

The pass-record cache key is
`passed-<pass-input key>-<runner-environment SHA-256>-<run ID>-<run attempt>`.
The environment digest includes `RUNNER_OS`, `RUNNER_ARCH`, `ImageOS` and
`ImageVersion`, so two hosted images in a rollout can each record a pass for
identical repository inputs. Those fields are also compared inside the tiny
record. No stored pass key starts with `mbx-`, so the compiler-cache cleanup
script ignores it.

A cache entry cannot be replaced, and the record is saved before the job's post
hooks run. A source job that fails in a post hook leaves a record that every
lookup rejects. The run ID and attempt in the key let the next run that passes
save its own record. A lookup restores the newest record under the key without
the run suffix, and accepts it only when the record names the run in the
restored key and that run's job succeeded.

Only `pull_request` events restore records. Relevant main pushes and manual
dispatches always run the selected tasks and record passes, so main keeps
refreshing compiler bundles. No job's `cache-mode` or mbx save/restore policy
changes. Each task looks up its pass after checkout, Rust setup and both key
computations. A reusable record matches the task, pass-input key, environment
and the run attempt in its restored key. Missing image or run identity,
malformed records, cache errors or an unavailable source-job API run
verification.

Action cleanup hooks run after the record save. Reuse therefore asks GitHub's
jobs API whether the originating `CI <task>` job completed successfully,
including its post hooks. The checks job has read-only Actions permission. It
reads the API's first page and reuses a pass only when that page lists every job
of the run attempt, so a second job of the same name cannot hide on a later
page. An unlisted or unfinished task runs again.
The owner selected a deadline of ten seconds for this optional lookup. It covers
both response headers and the JSON body. An aborted lookup runs verification.
Completion consumes that successful decision without another API request.

A hit skips system-package setup, Bun setup and installation, compiler-cache
restore, builds, tests, Clippy and the headless report upload. Dependency audits
and their lockfile-coverage check still run in the selected `rust` task because
the advisory database changes independently. The final task guard requires
successful verification outcomes or the proved pass decision with matching
skipped build steps. The log names the task, full image-specific pass cache key
and the source run URL.

[GitHub cache scopes](https://docs.github.com/en/actions/reference/workflows-and-actions/dependency-caching#restrictions-for-accessing-a-cache)
isolate PR records from other PRs and from main. Main's records are available to
PRs, while a PR's saved record is available to later runs of that PR. Cache
eviction only causes verification to run again. Hits still briefly occupy a
job slot for setup and lookup; hosted runs must measure the queue savings.

Change detection selects a verification matrix. It disables fail-fast so a
failed task does not cancel the remaining checks. Checks that build the same
workspace with the same settings share one task, so they share one setup and
one cache:

- `docs`: documentation and whitespace checks;
- `helm-engine`: Go vet, tests, digests and licenses of `tools/helm-engine/`, only for
  changes to it, its build script or its digests;
- `frontend-e2e`: `e2e:fast`, separate from the frontend checks and compiler
  integration tests in the `Frontend checks` job;
- `rust`: desktop Rust tests, Clippy and dependency audits;
- `gpui-clippy` and `gpui-test`: GPUI Clippy, and library, native and text-fit
  tests. Text fit (`rust/gpui/tests/text_fit.rs`) lays out the browser-mock
  fixture with the bundled fonts, so `gpui-test` installs Bun, exports the
  fixture, and keys its pass on `src` and `e2e/parity/visual` too. Frontend
  changes select `gpui-test` as well as Rust changes, as they do for the server
  tasks;
- `server`: a check that the server's dependency tree holds no GPUI, windowing
  or webview crates, API-only server tests and Clippy, then the browser UI
  build, default-feature server tests and Clippy, the server build and
  HTTP/WebSocket lifecycle verification.

The default-feature server checks build the real browser assets that
`rust/server/build.rs` embeds. The API-only checks run before that build, so
they prove the server does not need those assets. Native build prerequisites are installed
only when `pkg-config` cannot resolve them. Caching compiler outputs does not
supply missing system libraries.

Nix retains its existing push/manual gate and runs after the matrix, so it does
not exceed the same concurrency budget. The required check remains
`Typecheck and test`. It requires successful change detection, the frontend job,
every selected matrix task and Nix job to pass. A reused Rust task remains a
successful matrix job with explicit pass-record evidence. Unexpected job skips, failures and cancellations
fail the gate. Same-repository labeled release PRs retain their existing skip
policy.

The short jobs target warm PR feedback. Hosted cold/warm runs must confirm the
cache transfer time, hit rates and wall time; local regression tests do not prove
a three-minute job or the overall three-to-four-minute goal.

Standalone and release E2E on Linux share one objects cache, which holds the
desktop and the headless server build. The primary Kubernetes version saves it
on pushes to `main`; the scheduled matrix and release E2E restore it and never
save. These jobs set `CARGO_PROFILE_DEV_DEBUG=line-tables-only` like CI: a job
whose compiler flags differ from the saver's misses the cache. The macOS and
Windows desktop smoke jobs build without a cache. They run nightly or by hand,
and the Linux caches that pull requests restore take about 7.5 GB of the
repository's 10 GB cache quota (cache list of 2026-11-13).
The Cargo shim installed by
`scripts/ci-mbx-cargo.mjs` also wraps Cargo launched by Bun.
`MBX_TARGET_VIEWS=0` preserves the target paths consumed by E2E and packaging.

Native desktop and headless server release builds use mbx's `local` backend.
They neither restore nor save shared compiler outputs, following the upstream
[production release guidance](https://mr-boxington.jdx.dev/github-action#production-releases).
Container and Nix builds keep their existing build paths. CodSpeed retains its
Rust dependency cache.

CI, Parity and the Linux E2E jobs install Bun packages without a download cache.
Server packaging, the release frontend build, and the macOS and Windows desktop
smoke jobs restore Bun's download cache on each OS and still run
`bun install --frozen-lockfile` after restoring it. Caches
do not replace verification. Compiler-cache misses run the same checks; only the
separate exact-input pass records above can reuse completed Rust verification.

PR runs skip Nix builds, including release PRs. Relevant pushes to `main` and
manual CI runs retain the Nix build gate. The daily Nix lock refresh builds its
packages before opening a PR, and release tags retain advisory Nix builds.

The `Dependabot auto-merge` workflow squash-merges Dependabot PRs, majors
included, once every check on the head commit has passed. That includes Parity,
which main does not require. It runs whenever CI, Parity or CodSpeed is
requested, starts, or finishes on a Dependabot PR, reruns included. It arms
GitHub auto-merge only when the latest run of each of those workflows on the
head has succeeded and every advisory check has passed, so auto-merge then waits
only for the required ones. A PR that can already merge merges directly. Parity's
shards have no check run until they queue, and a run that fails to start creates
none, so green checks alone do not prove Parity passed. It disarms auto-merge
whenever one of those runs starts again or a check fails. When the PR changes `bun.lock`, it first
commits a `bun.nix` regenerated with the default branch's flake, and that commit
starts the PR checks again. Writes use `NIX_LOCK_REFRESH_TOKEN`, so the merge
starts main's push workflows. The job reads the PR's `bun.lock` through the API
and never checks out PR code. An unresolved review thread still blocks the merge.
Dependabot stops rebasing a PR after the `bun.nix` commit; comment
`@dependabot recreate` on a conflicted one.

Nix currently rebuilds without a persistent store cache. Check the repository's
GitHub cache usage before adding one. A whole-store Nix cache can evict Rust
caches. Cache storage and billing settings are unchanged by the workflows.

To evaluate a CI change, compare job queue, setup, execution, and cache upload
times in GitHub Actions on comparable revisions. Include both cold and warm
runs. Local workflow regression checks validate orchestration, not hosted cache
hits or an end-to-end speedup.

## Benchmark selection on pull requests

CodSpeed runs every frontend benchmark and all six Rust shards on pushes to
`main` and manual runs, keeping complete baselines. Pull requests select frontend
benchmark files whose transitive imports changed. The selector uses Vite's parser
and resolver with `vitest.config.ts`, including aliases, extension lookup,
re-exports and literal dynamic imports. It does not execute the benchmark code.
Computed imports, globs, runtime file reads, unsupported source formats and
unresolved imports keep their dependent benchmarks selected on every PR.

Lockfiles, package manifests, Vitest, Vite, Svelte and TypeScript configuration,
environment files and the benchmark harness select every frontend file. Fixture
modules select their importers through the same closure. Rust retains its
conservative full-lane fixture rule. Unrelated E2E and test files, documents and
workflow files select no benchmarks unless imported by one.

The CodSpeed workflow and `.github/actions/codspeed-run/` select both lanes.
Changes elsewhere under `.github/` do not select a lane. The selection scripts and
their orchestration tests select both lanes; frontend import-resolution and
grouping scripts select the frontend lane. Rust's cache-key and Cargo-shim scripts
select only Rust. Rust keeps its six-shard selection for backend source, manifests,
toolchain and Cargo configuration changes. The separate GPUI and server
workspaces do not select Rust benchmarks.

Frontend jobs use the measured file and case durations from run `43322953935` in
`scripts/codspeed-benchmark-suites.mjs`. The selector chooses the fewest groups
whose predicted duration fits within that run's existing eight-group maximum.
It preserves the case filters and benchmark identities. No selected file means
no frontend job. New files without measurements run unfiltered in one job,
pending measured durations. A selection failure runs all frontend files without
name filters and all Rust shards. Cache keys, saving and access modes are unchanged.

The detection summary lists every frontend file's selection reason and the Rust
shards. The gate summary records job results. Failed, cancelled or unexpectedly
skipped selected jobs fail `CodSpeed Performance Analysis`; legitimate empty
selections pass. Labeled same-repository release PRs retain their existing skip
policy. Unchanged benchmarked code does not block a merge on performance results.

CodSpeed [fills omitted results from the baseline and marks them skipped](https://codspeed.io/docs/features/partial-runs).
Uploads stay in one workflow with the same authentication, following its
[sharding contract](https://codspeed.io/docs/features/sharded-benchmarks).
Removed benchmarks remain skipped until archived in CodSpeed.

## Verification Before Completion

`bun run check` runs Rust formatting, the CI orchestration tests, the shared
frontend gate, and the shared Rust workspace checks. CI runs `bun run test:ci` before installing frontend
dependencies and uses `bun run check:frontend` for the deterministic frontend
checks and production build. Dependency audits, native host builds, and E2E jobs
run separately in CI.

Run the smallest checks that cover the work:

- docs-only: `bun run docs:check` and `git diff --check`
- frontend: `bun run typecheck` and nearest `bun test`
- backend: `bun run rust:check` and nearest `bun run rust:test`
- behavior change: nearest E2E spec (`bun run e2e:fast` or `bun run e2e:real`) or existing focused test; see the Testing rules in `AGENTS.md`
- host integration: `bun run e2e:desktop-smoke` or `bun e2e/headless-smoke.ts --browser`
- release change: `bun run release:dry-run`
- guarded operation: relevant ADR checklist plus nearest frontend/backend checks

If a check cannot run, record the exact blocker and what remains unverified.

## Interaction recordings

Settings → Diagnostics → Record interactions measures each click, drag, key, and
scroll in the browser: input-to-paint time, dropped frames against the
measured refresh interval, and DOM nodes added, removed, and changed, grouped by
source. Dev builds group by Svelte file and line. Release builds have no source
locations and fall back to `data-testid` attributes and ARIA roles, which the app
sets on few elements, so release attribution is coarse; profile in a dev build to
find the component. Enable diagnostics as well to include backend command
timings. Entries stay in memory, and Copy outputs JSON lines.

Under `bun run dev`, the Vite server also appends each entry to
`e2e/artifacts/dev-interactions/<server-start>.jsonl`. `bun run perf:interactions
[file]` summarizes the newest recording, or a pasted copy. Recording adds
overhead. Keep recording enabled in both runs when comparing results.

## Startup and memory baselines

`bun run build` writes `.e2e/reports/frontend-bundle.json` outside the shipped
assets. `bun run perf:startup` builds the existing E2E desktop flavor in **release**
mode with the production minified frontend, then records an isolated launcher
scenario in `e2e/artifacts/desktop-<run-id>/startup.json`. Use `--run-id <id>` for an
explicit new run identifier. It creates no cluster, uses only the smoke runner's
synthetic loopback kubeconfig, and removes its temporary profile on completion.
It never reads the user's kubeconfig. Reports remain local and ignored by Git.

On headless Linux/WSL, use the runner to launch Xvfb and a private D-Bus/keyring
with a disposable home and XDG directories:

```sh
bash scripts/headless-desktop.sh bun run perf:startup
bash scripts/headless-desktop.sh bun run e2e:desktop-smoke
```

A private D-Bus session alone does not isolate the keyring's on-disk default
alias. Use the runner rather than starting the keyring against your real home.
On a small VM, set `CARGO_BUILD_JOBS=1` for the build if necessary; record the
setting when comparing build times.

The runner checks for KubeCove processes and occupied frontend/automation ports
before building and again before launch. It refuses an existing instance rather
than restarting it. The embedded WDIO service owns the app it starts; interrupt
cleanup signals only this run's process group (or exact process tree on Windows).
No production command, permission, or automation bridge is added. IPC timing is
compiled in only with `KUBECOVE_PUBLIC_PROFILE=true`; ordinary builds retain only
eight one-time User Timing marks. Runtime logs and screenshots are not profile
artifacts.

Readiness times are milliseconds from the WebView's `performance.timeOrigin`,
not from operating-system process creation. Marks record the first occurrence
per document and are reported in observed chronological order:

| Mark | Meaning |
| --- | --- |
| `frontend-entry` | The early entry dependency begins evaluation, before the Svelte application graph evaluates. Parsing/loading before this point is not isolated. |
| `svelte-mount` | Svelte's root `mount` returns with the initial DOM attached; this does not assert a painted frame. |
| `path-restored` | The app has read and applied the saved launcher/workspace path, or completed the no-saved-path branch. |
| `launcher-ready` | The launcher has successful kubeconfig-source and context results. It does not wait for namespace discovery in the creation form. |
| `workspace-ready` | The workspace shell mounts with its initial navigation state. This does not assert resource readiness. |
| `kubeconfig-ready` | The first successful typed `get_kubeconfig_sources` call settles. |
| `base-scope-ready` | The resource browser has source readiness and successful namespace and resource-kind discovery. |
| `first-resource-rows` | A visible table has non-placeholder successful resource data and at least one uncollapsed resource entry after the DOM update. Empty results and collapsed group headers do not count as rows. |

IPC summaries aggregate completed invocations by command name: count, errors,
total duration, and maximum duration. Time includes frontend serialization,
bridge scheduling, backend work, and response decoding; it is not a backend CPU
measurement. The first 1,000 completed calls are retained; `limitReached` exposes
truncation. Arguments, results, errors, resource names, and kubeconfig paths are
never recorded. The memory sample follows the launcher snapshot and uses the
existing `get_app_usage_metrics` contract. Host, WebView, and other-child resident
bytes are process groups, not allocation attribution; shared pages can be counted
more than once. Optional Chromium JS heap bytes are separate and must not be
added to process memory. Missing groups and unsupported heap inspection are
`null` with an explicit reason, never zero.

Bundle sizes include every emitted file, with input ownership and chunk imports.
Public assets are included alongside generated chunks and styles. Schema version 2
records source ownership without per-input byte estimates, which are not comparable
between bundlers. `rawBytes` is
emitted file size; gzip level 9 and Brotli quality 11 are deterministic per-file
compression comparisons, not installer sizes or measured network transfers.
Totals include deferred chunks. Reports exclude timestamps and absolute source
paths so identical builds can be compared directly.

Repeat measurements with the same source, lockfiles, build settings, OS, viewport,
and user path. Source SHA and dirty state are recorded. This initial scenario is
`launcher-fresh-profile`: it includes E2E automation overhead, does not flush OS
filesystem caches, and is not a packaged-installer or restored-workspace test.
Workspace, base-scope, and resource marks are explicitly `not-reached` here.
Do not interpret them as zero-cost or use this launcher run to choose a resource
retention policy. Windows and macOS/Linux WebKit results must be recorded
separately before making cross-platform performance claims.
