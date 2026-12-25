# Code Organization

The app shape is described in [product-and-architecture.md](../product-and-architecture.md).

## Svelte Frontend

### `src/app/svelte/`

App shell, surfaces, settings, navigation, and cross-feature wiring. Keep product-area behavior in its feature.

### `src/features/<area>/`

Feature folders own product-area Svelte components, helpers, tests, and types. Import another feature only through its public entry point. Current areas include `argo`, `app-updates`, `command-palette`, `external-metrics`, `gitops`, `helm`, `incidents`, `live-sessions`, `plans`, `rbac`, `remote-connection`, `resource-detail`, `resources`, `session-dock`, and `workspaces`.

Create a feature folder when a product area has several components or helpers that are not reusable elsewhere.

### `src/components/`

Generic Svelte UI only: shared layout, generic displays, and primitives in `ui/svelte/`. A component used by one feature belongs in that feature. A component that imports feature code is not generic.

### `src/lib/`

Typed Tauri wrappers, frontend-safe contracts, stores, query keys, and pure shared logic. No feature-specific UI behavior.

## Backend (`rust/src/`)

`rust/crates/` contains private Rust workspace crates for frontend contracts, Kubernetes/session infrastructure, resource inspection, live sessions, GitOps, and host support. The desktop package remains the composition root; the server stays outside the desktop workspace's package selection.

The desktop `commands/` module composes domain APIs and coordinates workspace cancellation. Domain `commands/` implementations live in `rust/crates/`; frontend-safe contracts live in `crates/models/`. Keep kubeconfig contents, tokens, certificates, and unnecessary raw Kubernetes objects out of models. Shared Kubernetes clients and session infrastructure belong in `crates/kube/`. See the [crate map](../../rust/crates/README.md) before introducing cross-domain dependencies.

`rust/server/` is the headless binary's separate workspace. It owns authenticated HTTP and WebSocket adapters, session ownership, and server startup. It calls the existing backend facade through `crates/kube/src/runtime.rs`'s transport seam with the `desktop` feature disabled.

`rust/gpui/` is the opt-in native client's separate Cargo workspace. It owns GPUI Kit presentation and its host runtime, and calls shared Rust commands with Tauri features disabled. Shared frontend acceptance scenarios live in `e2e/parity/`. See [ADR 0029](../decisions/0029-gpui-native-client-and-feature-parity.md).

`tools/helm-engine/` is the Go program that renders Helm charts for the Rust backend. It is a sidecar without cluster access, see [ADR 0050](../decisions/0050-helm-release-management.md).

`deploy/` contains operator-applied deployment examples for the headless server. The root `Dockerfile` builds its container image; these files are not app runtime installation paths.

`.oss-scanner/` contains the offline security-audit build environment, threat model, and maintainer enrollment instructions for Anthropic OSS Scanner.

`.agents/skills/` contains project-local agent skills. `.claude/skills/` contains only relative symlinks to them, so Claude Code and Codex load one copy.

## Cross-Cutting Rules

- The frontend uses typed Tauri wrappers. It never calls Kubernetes or a local shell directly.
- Cluster data crosses the typed Tauri boundary only.
- Live sessions follow [ADR 0003](../decisions/0003-guarded-live-sessions.md); other changing operations follow [ADR 0004](../decisions/0004-guarded-cluster-operations.md).
- Security-boundary changes require an ADR.
- A new top-level `src/` or `rust/src/` directory requires a one-line entry here first.
- `scripts/` is maintainer automation, never app runtime code.
