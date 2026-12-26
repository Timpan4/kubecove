---
name: kubecove-design
description: Use for KubeCove Svelte and GPUI interface work, component selection, visual parity and design review.
---

# KubeCove UI workflow

1. Read `AGENTS.md`, `docs/handbook/design-system.md` and `scripts/design/registry.json`. Find the closest production consumer in each client. Inspect the current render before changing it. Keep the existing layout and interaction model unless the brief changes them.
2. Use public controls. Changes to Bits UI, its wrappers or indirect overrides require explicit approval. Keep Kubernetes decisions and permissions in Rust.
3. For an existing role, extend the paired implementation. Put generic web components under `src/components/design` and native helpers in `rust/gpui/src/design.rs`. Keep feature-specific components in their area. For new shared roles add a registry entry, handbook row and paired gallery specimens or a named production visual view. Add a shared scenario with meaningful assertions.
4. Use `src/components/design/tokens.json` for paired dimensions and colors. Run `bun scripts/design/tokens.ts --write` after edits. Keep existing platform theme and motion APIs.
5. Run `bun run design:check`, applicable repository checks, `bun run design:gallery` and the affected parity scenarios. Use the verify-kubecove skill for additional mock journeys. Check text fit, keyboard focus, loading, empty, stale, permissions and error states. Inspect both captures at 100% and compare with the prior render. Explain any intentional divergence.
6. Never update a baseline to silence a failure. Narrow or remove old exceptions as screens migrate. If a render cannot run, report the exact missing evidence.
