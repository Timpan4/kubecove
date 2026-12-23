# Rust crate split and build-turnaround evidence

## Scope

The desktop package now composes six private backend crates: models, Kubernetes/session infrastructure, resource inspection, live sessions, GitOps and host support. See [the crate map](../rust/crates/README.md). Inspection, live sessions and host support can compile independently after their common prerequisites. GitOps depends on live forwarding, but not on resource inspection. The split changes compilation boundaries, not command payloads or runtime behavior.

The server remains a standalone workspace with a separate lockfile and target directory. Its normal/build dependency tree must remain free of Tauri and webview packages.

## Failure modes checked during extraction

- Cyclic dependencies through workspace cancellation, Argo connections, Flux kind metadata or Helm's dynamic projection helpers.
- Duplicated task-local session scopes, cancellation markers, client caches or credential state after moving modules.
- Desktop command macros or E2E source-isolation flags not propagating through crate features.
- Server feature unification accidentally enabling Tauri.
- Cargo tests/lints covering only the composition package and silently skipping relocated unit tests.
- Manifest-relative kubeconform paths and relative JSON fixtures resolving from the wrong directory.
- Benchmark adapters depending on crate-private fields/functions across the new boundaries.
- Release/source-filter paths or Markdown references continuing to point at removed files.

Existing contract, cancellation, source-isolation, forwarding, GitOps and server-parity tests are retained. Unit tests were not rewritten to mirror the new crate layout.

## Measurement protocol

Baseline (`d54282f`) and split use Windows x64 on an AMD Ryzen 7 9800X3D, Rust/Cargo 1.98.1, the existing default development profile and `RUSTC_WRAPPER=sccache`. No target, linker, LTO, codegen-unit or optimization settings were changed. The baseline was recorded before moving sources. Generated evidence stays under ignored `e2e/artifacts/rust-crate-split/`.

Workload:

```sh
cargo build --locked --manifest-path rust/Cargo.toml --no-default-features
# After warmup, invalidate one representative source timestamp, then rebuild.
touch <source>
time cargo build --locked --manifest-path rust/Cargo.toml --no-default-features
```

Three samples per source were collected. Sources are usage monitoring, typed core-resource summaries, and Argo Application summaries. After extraction, the corresponding files are under `crates/host/src/usage.rs`, `crates/inspection/src/commands/resources/summary_core.rs`, and `crates/gitops/src/commands/argo/applications.rs`.

This is a warm, timestamp-invalidated rebuild with unchanged contents, not a clean build or a historical semantic-edit benchmark. It measures Cargo/rustc incremental invalidation and final library linking. It does not establish desktop launch/build, release-build, macOS or Linux speedups. Initial dependency compilation, unrelated machine load and compiler caches can materially affect timings; do not compare initial warmup time with incremental samples.

## Results

All values below are shell elapsed seconds, three samples per source:

- Usage: baseline **9.900, 9.628, 8.398**; split full-library build **29.989, 34.507, 16.803**.
- Core-resource summaries: baseline **8.521, 8.644, 9.367**; split full-library build **17.976, 9.027, 17.666**.
- Argo Applications: baseline **8.759, 9.427, 8.201**; split full-library build **18.379, 16.724, 26.553**.

**These runs do not demonstrate an end-to-end compilation speedup.** The split full-library builds were slower, with substantial variance, on a machine concurrently running other build/benchmark work. The observations must not be presented as a 30–40% improvement or as a clean, controlled before/after comparison. Further same-load profiling is needed before making a full-app build-time claim. Release and cold-build effects remain unmeasured.

The narrower invalidation boundary is verified by Cargo's output:

- touching `host/src/usage.rs` rebuilt only `kubecove-host` and the root;
- touching the resource summary rebuilt only `kubecove-inspection` and the root;
- touching the Argo summary rebuilt only `kubecove-gitops` and the root.

Other domain crates were reused. The root still generates the original `staticlib`, `cdylib` and `rlib` artifacts; this work intentionally does not drop an artifact contract to make the crate-split comparison look better. A later `--timings` probe reported 11.51 seconds in the host crate and 18.26 seconds in the root, with 40.05 seconds total, reinforcing the need to profile full artifact generation separately rather than assume the split alone solves turnaround.

### Focused development workflow

The split also makes domain-only builds possible. After warmup:

```sh
cargo build --locked --manifest-path rust/Cargo.toml --no-default-features -p kubecove-host
cargo check --locked --manifest-path rust/Cargo.toml -p kubecove-inspection
cargo test --locked --manifest-path rust/Cargo.toml --no-default-features -p kubecove-live
```

A timestamp-invalidated host-only build took **4.717, 2.500, 4.530 seconds**, and compiled only `kubecove-host`. This is a smaller workload that skips the final application artifacts, **not an apples-to-apples speedup for the full app**. Use focused package checks while iterating, then the workspace gates before completion.

## Verification

- Workspace default tests: **369 passed**, two existing ignored fixtures.
- Workspace GUI-free library tests (`cargo test --workspace --no-default-features --lib`): **361 passed**, one existing ignored subprocess fixture (launched by its parent test).
- Focused infrastructure tests with `e2e` enabled: **78 passed**, including loopback kubeconfig isolation and context validation.
- API-only server tests: **66 passed**, two existing ignored fixtures.
- Workspace check and all-target/all-feature Clippy with `-D warnings`: passed, including E2E/benchmark compilation and cross-crate Tauri command macros.
- Server normal/build dependency tree: no Tauri, GTK, Wry or WebKit packages.
- Server Clippy is blocked on Windows by pre-existing unused Unix-side imports in untouched `server/src/files.rs:2–3` (`fs`, `OpenOptions`, `Write`); those platform-specific paths were not deleted to silence the local lint.
- Workspace formatting, documentation checks, frontend typecheck/lint and whitespace checks: passed. Frontend lint reports only existing warnings/informational diagnostics. The release dry run also passed (it validates `origin/main` release metadata, not this branch's native packaging). The standalone server's full rustfmt check still reports pre-existing formatting in untouched `api_tests.rs` and `sessions_tests.rs`; the changed dispatch file is formatted.
- CI/CodSpeed workflow regression run: **102 passed, one failed** in the existing Windows temporary-Git whitespace fixture (`EPERM` during temporary-directory cleanup); the new crate, Docker-context and GUI-free checks passed.

No cluster resources were deployed or modified. Native desktop launch/cluster E2E, macOS/Linux execution, the server's embedded-web-UI variant, Docker image builds and Nix builds remain unverified locally. The embedded variant needs the absent `dist/` frontend build; Docker and Nix executables are unavailable on this host. Raw logs and the Cargo timing report are under `e2e/artifacts/rust-crate-split/`.

## GPUI client edit loop

Measured 2026-11-10 on main at `1b278cc`: Linux x64, 16 threads, 30 GiB RAM, rustc 1.99.1, Cargo through mbx 1.29.2, per-checkout target and build directories, `nice -n 10`. The crate `kubecove-gpui` held 71,696 lines in 254 files. Each row is one sample taken after a one-line comment edit in `rust/gpui/src/inspector/helm_page.rs` unless the row says otherwise. CPU time is user plus system time. Other work held the load average between 1 and 11, so treat differences of a few seconds as noise.

| Loop | 1 job | 14 jobs |
| --- | --- | --- |
| `cargo clippy --all-targets`, later edit | 5.4 s | not measured |
| `cargo clippy --all-targets`, first edit in the checkout | 13.6 s | not measured |
| `cargo test --lib --test native --no-run`, later edit | 16.8 s | 7.8 s |
| Same build after a comment edit in `src/inspector.rs` | 12.2 s | 9.4 s |
| Same build, first edit in the checkout | not measured | 29.8 s, 61 s of CPU time |
| Same build, fresh worktree with unedited sources | not measured | 27.6 s, 71 s of CPU time |
| `cargo test --lib --test native`, run only | 15.7 s | not measured, the run compiles nothing |
| `cargo test --test parity --no-run`, later edit | 10.8 s | 6.6 s |
| `PARITY_PREFIX=helm. bun run e2e:parity`, six scenarios, run only | not measured | 11.1 s |
| `cargo test --release --test frames --no-run`, fresh worktree | not measured | 70.4 s, 491 s of CPU time |
| `cargo test --release --test frames --no-run`, later edit | not measured | 48.1 s, 285 s of CPU time |

What the samples show:

- Dependencies cost nothing after the first build. In a fresh worktree mbx restored 934 of 960 check units and 517 of 538 debug build units from its cache.
- In the 16.8 second build at one job, the library took 7.1 seconds, and the native test crate, the application binary and the unit-test harness about 3 seconds each. With 14 jobs the library took 4.7 seconds and the other three overlapped.
- Each link took 0.5 to 2.0 seconds with rust-lld.
- mbx compiles workspace crates without incremental state until the first source edit in a checkout, which is why the first edit costs about 30 seconds and later edits about 8.
- The release profile has no incremental state. Every release rebuild compiles the whole library again: 10.5 seconds of frontend and 23.7 seconds of code generation with 14 jobs. The CPU time of 285 seconds is a lower bound for the same rebuild at one job.
- Type checking the whole library after an edit took 1.9 to 4.6 seconds, so splitting the crate would save a few seconds per edit at most.
- At 14 jobs the release rebuild's compilers held at most 3.4 GiB of resident memory in total, and the machine's available memory stayed above 20 GiB. The largest single process in the debug builds held 3.0 GB at both job counts.

Limits: the edits were comments, so a change to a function body may regenerate more code. A dependency build without a warm mbx cache was not measured, and that is the case in which parallel compilers and linkers once exhausted memory, before dependency debug info was turned off. Windows and macOS were not measured. Logs and Cargo timing data stay under the ignored `rust/gpui/target/study/` of the checkout that ran them.

## Release profile

The desktop and server releases use fat LTO, one codegen unit and size optimization for
dependencies. The crates that draw frames, shape text, serve requests, or decode and
summarize cluster data keep `opt-level = 3`. Measured on 2026-12-22 on Linux x64 against
0.17.9:

| Binary | 0.17.9 | Now |
| --- | --- | --- |
| `kubecove-gpui` | 95.9 MB | 55.3 MB |
| `kubecove-server`, slim | 38.6 MB | 28.0 MB |
| `kubecove-server`, with web UI | 43.4 MB | 32.9 MB |

- A package override for the crate being built makes Cargo pass `strip=debuginfo`, which
  left 5 MB of symbols in the server. Set that crate's level through the profile instead.
- The server crate instantiates the JSON serialization of every response. At
  `opt-level = "s"`, a cached list of 10,000 Pods took 10 ms instead of 6 ms.
- The YAML crates keep `opt-level = 3`. On the backend benchmarks, measured 2026-12-23 with
  the server profile, that made JSON and YAML output about 13% faster for 44 KB. Many of
  those benchmarks varied by 10% or more between rounds. Parsing a Helm manifest with mixed
  documents took 5% to 8% longer.
- Profile-guided optimization changed the same benchmarks by about 1% overall. List decoding
  took 3% to 8% less time, KYAML output took 77% longer, and the benchmark binary grew 14%.
  `target-cpu=x86-64-v3` made no measurable difference. Neither is used. Frame drawing,
  macOS and Windows were not measured.
- `opt-level = "s"` for every crate gives a 50 MB desktop binary, so half of 0.17.9 is out
  of reach through the profile alone.
- The desktop release also packs relocations, which needs glibc 2.36. The AppImage already
  needs up to 2.39 from its Ubuntu 24.04 build runner. The server does not pack them,
  because it runs on glibc 2.34.
