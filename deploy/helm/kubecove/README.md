# KubeCove Helm chart

Installs `kubecove-server` with per-user Kubernetes access. Start with [Per-user Kubernetes access](../../../docs/kubernetes-users.md), which covers installation, user management, hardening and migration. [`values.yaml`](values.yaml) documents every option.

`helm uninstall` keeps the `users.kubecove.io` custom resource definition, so users and blocks survive a reinstall. Deleting the definition deletes them.

Check a change to the chart with `bun test tests/helm-chart.test.ts`, and against real API servers with the [per-user access test](../../../e2e/per-user-access/README.md).
