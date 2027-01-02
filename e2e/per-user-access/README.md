# Per-user access test

Runs the [Helm chart](../../deploy/helm/kubecove) and `kubecove-server` against real Kubernetes API servers and a local OpenID Connect provider ([ADR 0056](../../docs/decisions/0056-kubernetes-native-users-and-access.md)). Each version starts `etcd` and `kube-apiserver` as plain processes in a temporary directory, and a second pair for the registered cluster. It needs no container runtime or root and touches no existing cluster.

[Server CI](../../.github/workflows/ci.yml) uses a [pinned envtest build](../kubernetes-versions.json) for every minor in [ADR 0011](../../docs/decisions/0011-rolling-kubernetes-support.md). The runner tests up to three versions at once. On 1.38, the test also checks that Fleet can find an old `resource.k8s.io/v1beta1` manifest through the stable DeviceClass API and that only users with read access see it.

1. Download and unpack `envtest-v<version>-linux-amd64.tar.gz` for each version from the [controller-tools releases](https://github.com/kubernetes-sigs/controller-tools/releases). Check it against the hash in [`envtest-releases.yaml`](https://github.com/kubernetes-sigs/controller-tools/blob/main/envtest-releases.yaml). Put `etcd`, `kube-apiserver` and `kubectl` in a directory named after the version, such as `envtest/1.38.0/`.
2. Build the server: `cargo build --manifest-path rust/server/Cargo.toml --locked --no-default-features`.
3. Run `KUBECOVE_ENVTEST_DIR=/path/to/envtest bun run e2e:per-user-access`. Add `--versions=1.38.0` to run only that version, or set `KUBECOVE_SERVER_BINARY` to test another build. `helm` and `openssl` must be on `PATH`.

There are no nodes or controllers, so the test does not run containers, terminals or port forwards. It checks that Kubernetes authorizes or refuses those requests. Aggregated roles such as `view` are empty. The Kind variant covers both.

## Kind variant

`kind.ts` installs the chart with a real server image in a throwaway Kind cluster. Different people then open logs, terminals and port forwards on both per-user routes and, from Kubernetes 1.36, under the read-only cap. It also checks that blocking a person ends their session and terminal input, and that deleting a `User` deletes that person's saved workspaces. It is not part of CI.

1. Build the image: `docker build --target slim -t kubecove:access .`
2. Pick a node image from `images` in [`kubernetes-versions.json`](../kubernetes-versions.json).
3. Run `KUBECOVE_SERVER_IMAGE=kubecove:access KUBECOVE_KIND_NODE_IMAGE=<node image> bun run e2e:per-user-access:kind`. `kind`, `kubectl`, `helm` and `openssl` must be on `PATH`. Set `KUBECOVE_KIND_BINARY` for another `kind`.

For rootful Podman, set `KIND_EXPERIMENTAL_PROVIDER=podman`. The test's sign-in provider listens on the `kind` network's gateway. If a firewall blocks containers from reaching the host, set `KUBECOVE_KIND_PROVIDER_PORT` and allow that port from the `kind` subnet.
