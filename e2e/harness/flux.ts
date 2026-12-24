import { parseAllDocuments, stringify } from "yaml";
import { type LabObject, markOwned } from "./lab-owner";

/** https://github.com/fluxcd/flux2/releases/tag/v2.10.2. `sha256` is the line for install.yaml in flux_2.10.2_checksums.txt. */
export const fluxPin = {
	version: "2.10.2",
	manifest: "https://github.com/fluxcd/flux2/releases/download/v2.10.2/install.yaml",
	sha256: "428a968ef6b2bcb3c2b9b99ec03add8cf2384374c2df3fedb2e8c32e3c8fc374",
	// Multi-architecture index digests that ghcr.io reports for these tags.
	controllers: {
		"source-controller": { image: "ghcr.io/fluxcd/source-controller", version: "v1.10.3", digest: "sha256:bd319b86a104e1e9ead3b72031f6c34effb667d05392e5ac6dda2b3ada53637d" },
		"kustomize-controller": { image: "ghcr.io/fluxcd/kustomize-controller", version: "v1.10.3", digest: "sha256:1602681c9415de22d3dd9164b9e12713716e82856e1010c383b5f6dd3d5ccf4d" },
		"helm-controller": { image: "ghcr.io/fluxcd/helm-controller", version: "v1.7.3", digest: "sha256:c242ddc0cc273b3c9c40081e67245c5f3e943f24276792938a3185418f9d4ebd" },
	},
} as const;

export const fluxNamespace = "flux-system";
type FluxController = keyof typeof fluxPin.controllers;
export const fluxControllers: FluxController[] = ["source-controller", "kustomize-controller", "helm-controller"];

export function validateFluxPin(pin: { version: string; manifest: string; sha256: string; controllers: Record<string, { version: string; digest: string }> } = fluxPin) {
	if (!/^\d+\.\d+\.\d+$/.test(pin.version) || pin.manifest !== `https://github.com/fluxcd/flux2/releases/download/v${pin.version}/install.yaml` || !/^[a-f0-9]{64}$/.test(pin.sha256)) throw new Error("invalid immutable Flux pin");
	for (const { version, digest } of Object.values(pin.controllers)) if (!/^v\d+\.\d+\.\d+$/.test(version) || !/^sha256:[a-f0-9]{64}$/.test(digest)) throw new Error("invalid immutable Flux controller pin");
}

type Container = { image: string; args: string[] };

const isWanted = (name: string): name is FluxController => name in fluxPin.controllers;

/**
 * The release manifest reduced to the source, kustomize and helm controllers, as `flux install --components` renders it:
 * their CRDs, accounts, roles, Services and Deployments, with every image pinned by digest and no notification address.
 */
export function fluxManifest(source: string, owner: string) {
	const objects: LabObject[] = [];
	const deployed = new Set<string>();
	for (const document of parseAllDocuments(source)) {
		if (document.errors.length) throw new Error("the Flux manifest is not valid YAML");
		// SAFETY: the caller verified this file's checksum, and a Kubernetes manifest document has this shape.
		const object = document.toJS() as LabObject | null;
		if (!object) continue;
		const component = object.metadata.labels?.["app.kubernetes.io/component"];
		if (component && !isWanted(component)) continue;
		// This policy selects only the notification controller.
		if (object.kind === "NetworkPolicy" && object.metadata.name === "allow-webhooks") continue;
		if (object.kind === "ClusterRoleBinding") {
			// SAFETY: `subjects` is the RBAC v1 list of a ClusterRoleBinding.
			object.subjects = (object.subjects as { name: string }[]).filter(({ name }) => isWanted(name));
		}
		if (object.kind === "Deployment") {
			const name = object.metadata.name;
			if (!isWanted(name)) throw new Error(`unexpected Flux Deployment ${name}`);
			const pin = fluxPin.controllers[name];
			// SAFETY: `spec` is an apps/v1 DeploymentSpec.
			const { template } = object.spec as { template: { spec: { containers: Container[] } } };
			const [container, ...others] = template.spec.containers;
			if (others.length || container?.image !== `${pin.image}:${pin.version}`) throw new Error(`Flux manifest shape changed for ${name}`);
			container.image = `${container.image}@${pin.digest}`;
			container.args = container.args.map((arg) => arg.startsWith("--events-addr=") ? "--events-addr=" : arg);
			deployed.add(name);
		}
		objects.push(markOwned(object, owner));
	}
	const missing = fluxControllers.filter((name) => !deployed.has(name));
	if (missing.length) throw new Error(`the Flux manifest has no ${missing.join(", ")}`);
	return objects.map((object) => stringify(object)).join("---\n");
}
