Kubeconform sidecars pinned to v0.7.0.

Source: https://github.com/yannh/kubeconform/releases/tag/v0.7.0

This directory holds one binary each for macOS arm64 and x64, Linux arm64 and x64, and Windows x64.

Linux ARM64 uses `kubeconform-aarch64-unknown-linux-gnu`, downloaded from the
same v0.7.0 release as the existing sidecars. Its upstream archive SHA256 is
`cc907ccf9e3c34523f0f32b69745265e0a6908ca85b92f41931d4537860eb83c`, verified
against that release's `CHECKSUMS`. The binary is statically linked.

## Helm engine

`helm-engine-<target>` renders Helm charts ([ADR 0050](../../docs/decisions/0050-helm-release-management.md)).
It is built from `tools/helm-engine` and not checked in, because each binary is about 37 MB:

```sh
node scripts/helm-engine.mjs
```

`helm-engine.sha256` holds the digest of every target. The script and the container build refuse
another one. After a change to the helper, its dependencies or its toolchain, run
`node scripts/helm-engine.mjs --update`, and update `vendorHash` in `nix/helm-engine.nix`.
`helm-engine licenses` prints the licenses of the linked modules.
