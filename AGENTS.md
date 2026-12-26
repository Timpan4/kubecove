# KubeCove contributor guide

KubeCove is a Kubernetes workspace for inspection and guarded troubleshooting.
The GPUI desktop client (`rust/gpui/`) and Svelte web UI (`src/`) share a Rust backend.
GPUI calls it locally through `Backend`. Remote GPUI and the web UI use `kubecove-server` over HTTP and WebSocket.

## Before changing code

- Follow [CONTRIBUTING.md](CONTRIBUTING.md) for issue scope and [SECURITY.md](SECURITY.md) for private vulnerability reports.
- Use the [docs index](docs/README.md) to find the [architecture](docs/product-and-architecture.md) and [decision records](docs/decisions/) relevant to the change. Check each record's status and amendments.
- Use Bun for frontend packages and scripts. Include `bun.lock` changes with dependency updates.
- Follow the [engineering handbook](docs/handbook/README.md) for file placement, size limits and cleanup. Document new top-level directories under `src/` or `rust/src/` in [code organization](docs/handbook/code-organization.md) first.

## Kubernetes and security

- Keep inspection the default. Do not deploy to or modify a contributor's cluster. Use the runner-owned Kind lab for tests that create resources.
- Keep Kubernetes access, credential handling and authorization in Rust. Use `kube-rs` for discovery, list, get and watch. Never expose raw kubeconfig, credential material, arbitrary files or shell execution to the frontend.
- Show the target context and resource scope before an operation. Enforce permissions and required confirmations. Follow [guarded operations](docs/decisions/0004-guarded-cluster-operations.md) and the applicable rules for [port forwarding](docs/decisions/0003-guarded-live-sessions.md), [Pod exec](docs/decisions/0005-guarded-pod-exec-sessions.md), [YAML apply](docs/decisions/0006-guarded-selected-resource-yaml-apply.md) or [reviewed actions](docs/decisions/0024-resource-actions-review.md).
- Inspect Argo CD through Kubernetes CRDs and tracking metadata by default. [Connected API access](docs/decisions/0013-argocd-connected-inspection-and-operations.md) is opt-in.
- Keep the [product MCP server](docs/decisions/0028-read-only-mcp-server.md) read-only. Keep [test automation](docs/decisions/0035-gpui-e2e-flavor-and-agent-automation.md) out of production builds.

Write an ADR before changing security boundaries, host permissions, command authorization,
Kubernetes access, supported operations, Argo CD integration beyond approved scope,
long-lived storage of cluster data, the JavaScript runtime or the package manager.
An ADR is also required for a second router, table, state, styling or command-wrapper library.

## UI work in Svelte and GPUI

- Before designing or editing UI, read the [design system](docs/handbook/design-system.md), [component registry](scripts/design/registry.json) and [UI workflow](.agents/skills/kubecove-design/SKILL.md). Inspect both implementations and the nearest existing screen.
- Reuse the registered component and its public API. Extend it in both clients when needed. Keep product-specific layouts in their feature. Preserve the map, keyboard behavior, guarded actions and evidence semantics.
- Register new shared roles with paired examples, a shared parity scenario and handbook guidance. Use semantic tokens. Do not edit generated files by hand or increase the legacy allowance to make a check pass.
- Run `bun run design:check`, the affected parity scenarios and paired visual captures. Inspect the screenshots at actual size. Include the evidence and any remaining differences in the handoff.

## Implementation

- Declare server commands once in [`command_contract!`](rust/crates/models/src/command_contract.rs). Put handlers in the owning [domain crate](rust/crates/README.md) under `src/commands/`. Supply Rust serde models, TypeScript types, typed wrappers and user-visible errors.
- Svelte components use [`src/lib/tauri.ts`](src/lib/tauri.ts) for Kubernetes data. GPUI uses its typed `Backend` interface.
- **Bits UI changes require explicit permission.** Use public component APIs for feature work. A screen or tooltip request does not authorize changing, removing, replacing or overriding primitives, their styling or behavior, or shared wrappers under `src/components/ui/svelte/`. Explain the proposed change and get approval first. This includes indirect overrides through global CSS or dependency patches.
- Support macOS, Windows and Linux. Use portable paths and keyboard shortcuts. Check rendering-sensitive CSS in WebKit and Chromium.
- For performance changes, measure the affected path before and after. Use CodSpeed for deterministic benchmarks and Settings → Diagnostics for live command latency.

## Testing

Prefer end-to-end coverage of user behavior. For isolated logic, identify failure modes before coding.
Add regression tests that fail without the fix where practical. Keep E2E reports under `e2e/artifacts/`.

- Ship UI changes in both clients with a [shared scenario](e2e/parity/scenarios/) in the same PR, except for `desktop_only` behavior. Implement new actions in both drivers' area files. Keep shared hubs limited to registration and dispatch.
- Run both drivers with `PARITY_PREFIX=<area> bun run e2e:parity:agent`. Use `bun run e2e:parity` with the same prefix for step screenshots. The contract check covers scenario definitions. Running both drivers verifies behavior. See the [parity guide](e2e/parity/README.md) for selection and reruns.
- For styling and layout, compare both renders with `bun scripts/gpui-visual.ts <views>`. Run [text fit checks](e2e/parity/README.md#equal-tests-rule) for GPUI column widths, toolbars or text sizes.
- Use `bun run e2e:fast` for mock web flows, `bun run e2e:real` for server and Kind integration, or `bun run e2e:desktop-smoke` for native startup. Mock parity cannot verify live Kubernetes access or packaged apps.

## Before submitting

Run the [checks for the affected areas](docs/development-workflow.md#verification-before-completion) from the repository root.

| Change | Checks |
| --- | --- |
| Documentation | `bun run docs:check` and `git diff --check` |
| Frontend | `bun run typecheck`, `bun run lint`, `bun test e2e/parity/contract.test.ts` and relevant tests. Run `bun run svelte:check` for Svelte changes. |
| Rust | Check each [affected workspace](docs/development-workflow.md#rust-workspace-checks). The server and GPUI have separate manifests. Keep [GPUI build directories](docs/development-workflow.md#gpui-native-client-development) isolated per checkout. |

Review the [PR checklist](docs/handbook/pr-checklist.md). Report any blocked checks and what remains unverified.
