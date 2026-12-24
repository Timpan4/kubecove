# Per-user access test

Runs the [Helm chart](../../deploy/helm/kubecove) and `kubecove-server` against real Kubernetes API servers and a local OpenID Connect provider ([ADR 0056](../../docs/decisions/0056-kubernetes-native-users-and-access.md)). Each version starts `etcd` and `kube-apiserver` as plain processes in a temporary directory. It needs no container runtime or root and touches no existing cluster.

1. Download and unpack `envtest-v<version>-linux-amd64.tar.gz` for each version from the [controller-tools releases](https://github.com/kubernetes-sigs/controller-tools/releases). Check it against the hash in [`envtest-releases.yaml`](https://github.com/kubernetes-sigs/controller-tools/blob/main/envtest-releases.yaml). Put `etcd`, `kube-apiserver` and `kubectl` in a directory named after the version, such as `envtest/1.37.0/`.
2. Build the server: `cargo build --manifest-path rust/server/Cargo.toml --locked --no-default-features`.
3. Run `KUBECOVE_ENVTEST_DIR=/path/to/envtest bun run e2e:per-user-access`. Add `--versions=1.37.0` to pick versions, or set `KUBECOVE_SERVER_BINARY` to test another build. `helm` and `openssl` must be on `PATH`.

There are no nodes or controllers, so the test does not run containers, terminals or port forwards. It checks that Kubernetes authorizes or refuses those requests. Aggregated roles such as `view` are empty.
