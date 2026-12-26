import type { ManifestDiagnostic, ManifestProjectObject } from "./manifest-projects-types";
import type { PlanInputFile } from "./plans-types";

/** One project with an overlay pair, a chart and the Flux and Argo CD objects that share a values file. */

const deployment = (replicas: number, image: string, namespace?: string) => `apiVersion: apps/v1
kind: Deployment
metadata:
  name: payments-api${namespace ? `\n  namespace: ${namespace}` : ""}
spec:
  replicas: ${replicas}
  selector:
    matchLabels:
      app: payments-api
  template:
    metadata:
      labels:
        app: payments-api
    spec:
      containers:
        - name: api
          image: ${image}
`;
const service = (namespace?: string) => `apiVersion: v1
kind: Service
metadata:
  name: payments-api${namespace ? `\n  namespace: ${namespace}` : ""}
spec:
  selector:
    app: payments-api
  ports:
    - port: 80
      targetPort: 8080
`;
const secret = (token: string) => `apiVersion: v1
kind: Secret
metadata:
  name: payments-token
  namespace: payments
stringData:
  token: ${token}
`;
const overlay = (replicas: number, extra = "") => `namespace: payments
resources:
  - ../../base${extra}
images:
  - name: example/payments-api
    newTag: "2.4.0"
patches:
  - path: replicas.yaml
# replicas ${replicas}
`;
const replicas = (count: number) => `apiVersion: apps/v1
kind: Deployment
metadata:
  name: payments-api
spec:
  replicas: ${count}
`;

export const mockProjectFiles: PlanInputFile[] = [
	{ path: "apps/checkout-app.yaml", content: "apiVersion: argoproj.io/v1alpha1\nkind: Application\nmetadata:\n  name: checkout\n  namespace: argocd\nspec:\n  source:\n    path: charts/checkout\n    helm:\n      valueFiles:\n        - values-shared.yaml\n" },
	{ path: "apps/checkout-release.yaml", content: "apiVersion: helm.toolkit.fluxcd.io/v2\nkind: HelmRelease\nmetadata:\n  name: checkout\n  namespace: flux-system\nspec:\n  chart:\n    spec:\n      chart: charts/checkout\n      valuesFiles:\n        - charts/checkout/values-shared.yaml\n" },
	{ path: "base/deployment.yaml", content: deployment(1, "example/payments-api:2.3.0") },
	{ path: "base/kustomization.yaml", content: "resources:\n  - deployment.yaml\n  - service.yaml\n" },
	{ path: "base/service.yaml", content: service() },
	{ path: "charts/checkout/Chart.yaml", content: "apiVersion: v2\nname: checkout\nversion: 1.4.2\n" },
	{ path: "charts/checkout/templates/deployment.yaml", content: "apiVersion: apps/v1\nkind: Deployment\nmetadata:\n  name: {{ .Release.Name }}\n" },
	{ path: "charts/checkout/values-shared.yaml", content: "replicaCount: 3\nimage:\n  tag: 1.9.0\ndatabase:\n  password: mock-only-b\n" },
	{ path: "charts/checkout/values.yaml", content: "replicaCount: 1\nimage:\n  tag: 1.8.4\ndatabase:\n  password: mock-only-a\n" },
	{ path: "overlays/production/kustomization.yaml", content: overlay(3, "\n  - token.yaml") },
	{ path: "overlays/production/replicas.yaml", content: replicas(3) },
	{ path: "overlays/production/token.yaml", content: secret("mock-only") },
	{ path: "overlays/staging/kustomization.yaml", content: overlay(1, "\n  - token.yaml") },
	{ path: "overlays/staging/replicas.yaml", content: replicas(1) },
	{ path: "overlays/staging/token.yaml", content: secret("mock-only-staging") },
];

const object = (apiVersion: string, kind: string, name: string, namespace: string | undefined, path: string, yaml: string, redacted = false): ManifestProjectObject => ({
	object: { apiVersion, kind, ...(namespace && { namespace }), name },
	origin: { path, line: 1 },
	yaml,
	redacted,
});
const rendered = (count: number) => [
	object("apps/v1", "Deployment", "payments-api", "payments", "base/deployment.yaml", deployment(count, "example/payments-api:2.4.0", "payments")),
	object("v1", "Service", "payments-api", "payments", "base/service.yaml", service("payments")),
];

const token = (name: string) => object("v1", "Secret", "payments-token", "payments", `overlays/${name}/token.yaml`, secret("REDACTED"), true);

/** Objects by entry path. The empty path holds the plain manifests. */
export const mockProjectObjects = new Map<string, ManifestProjectObject[]>([
	["", [
		object("argoproj.io/v1alpha1", "Application", "checkout", "argocd", "apps/checkout-app.yaml", mockProjectFiles[0]?.content ?? ""),
		object("helm.toolkit.fluxcd.io/v2", "HelmRelease", "checkout", "flux-system", "apps/checkout-release.yaml", mockProjectFiles[1]?.content ?? ""),
	]],
	["base", [
		object("apps/v1", "Deployment", "payments-api", undefined, "base/deployment.yaml", deployment(1, "example/payments-api:2.3.0")),
		object("v1", "Service", "payments-api", undefined, "base/service.yaml", service()),
	]],
	["overlays/production", [...rendered(3), token("production")]],
	["overlays/staging", [...rendered(1), token("staging")]],
]);

const production = "overlays/production/kustomization.yaml";

/** Every kind of problem, errors first. */
export const mockProjectProblems: ManifestDiagnostic[] = [
	{ severity: "error", code: "yamlError", message: "This YAML could not be read. A mapping value is not allowed here.", origin: { path: "base/service.yaml", line: 8 } },
	{ severity: "error", code: "duplicateIdentity", message: "Deployment payments/payments-api is also defined in base/deployment.yaml.", origin: { path: "overlays/production/extra.yaml", line: 1 }, object: { apiVersion: "apps/v1", kind: "Deployment", namespace: "payments", name: "payments-api" } },
	{ severity: "error", code: "missingReference", message: "config.yaml is not in this project.", origin: { path: production, line: 4 }, fieldPath: "resources" },
	{ severity: "error", code: "remoteBaseRefused", message: "This resource is remote. KubeCove does not fetch it.", origin: { path: production, line: 5 }, fieldPath: "resources" },
	{ severity: "error", code: "unsupportedKustomizeFeature", message: "KubeCove does not run Kustomize generator plugins.", origin: { path: production, line: 12 }, fieldPath: "generators" },
	{ severity: "warning", code: "serverOwnedField", message: "The API server owns status, so it is not applied.", origin: { path: "base/deployment.yaml", line: 21 }, fieldPath: "status" },
];

export const mockSchemaProblems: ManifestDiagnostic[] = [
	{ severity: "error", code: "schemaViolation", message: "spec.replicas must be an integer.", origin: { path: "base/deployment.yaml", line: 6 }, fieldPath: "spec.replicas", object: { apiVersion: "apps/v1", kind: "Deployment", namespace: "payments", name: "payments-api" } },
	{ severity: "info", code: "schemaUnknown", message: "KubeCove has no schema for HelmRelease, so its fields were not checked.", origin: { path: "apps/checkout-release.yaml", line: 1 } },
];
