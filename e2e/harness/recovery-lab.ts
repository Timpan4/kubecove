import { readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { fluxControllers, fluxManifest, fluxNamespace, fluxPin, validateFluxPin } from "./flux";
import { httpdPackageName, httpdPins, validateHttpdPins, withGitHttp } from "./git-http";
import { type LabObject, markOwned } from "./lab-owner";
import type { Ownership } from "./ownership";
import { namespaceObject } from "./recovery-fixtures";

/** A second namespace whose Applications the lab's Argo CD manages, beside `argocd`. */
export const argoApplicationNamespace = "e2e-argo-apps";

/** Enables that namespace in the chart values. Argo CD manages itself, so its bootstrap values and its Application must agree. */
export function withArgoNamespace(source: string) {
	const anchor = /^( *)server\.insecure: true$/gm;
	if (source.match(anchor)?.length !== 1) throw new Error("the Argo CD values shape changed");
	return source.replace(anchor, `$&\n$1application.namespaces: ${argoApplicationNamespace}`);
}

type Tools = {
	record: Ownership;
	architecture: keyof typeof httpdPins;
	verified: (name: string, url: string, sha256: string) => Promise<string>;
	kubectl: (args: string[]) => Promise<{ stdout: string }>;
	apply: (file: string) => Promise<void>;
};

/** What `--recovery-lab` adds to the runner's own cluster. Deleting that cluster removes all of it. */
export function recoveryLab({ record, architecture, verified, kubectl, apply }: Tools) {
	validateFluxPin();
	validateHttpdPins();
	const owner = record.cluster;
	const applyObject = async (name: string, object: LabObject) => {
		const file = join(record.dir, `${name}.json`);
		await writeFile(file, JSON.stringify(markOwned(object, owner)));
		await apply(file);
	};
	return {
		/** Rewrites the seeded Application that Argo CD manages itself with. */
		async addArgoNamespace(applications: string) {
			await writeFile(applications, withArgoNamespace(await readFile(applications, "utf8")));
		},
		/** Writes the matching bootstrap values, and creates the namespace before Argo CD starts. */
		async argoValues(values: string) {
			await applyObject(argoApplicationNamespace, namespaceObject(argoApplicationNamespace));
			const file = join(record.dir, "argocd-values.yaml");
			await writeFile(file, withArgoNamespace(await readFile(values, "utf8")));
			return file;
		},
		/** Rewrites the materialized Git server so Flux can fetch from it, before it is first applied. */
		async addGitHttp(gitServer: string) {
			const pin = httpdPins[architecture];
			const archive = await verified(`busybox-extras-${pin.version}-${architecture}.apk`, pin.url, pin.sha256);
			await applyObject(httpdPackageName, { apiVersion: "v1", kind: "ConfigMap", metadata: { name: httpdPackageName, namespace: "e2e-system" }, binaryData: { "busybox-extras.apk": (await readFile(archive)).toString("base64") } });
			await writeFile(gitServer, withGitHttp(await readFile(gitServer, "utf8"), owner));
		},
		async installFlux() {
			const manifest = await verified(`flux-${fluxPin.version}.yaml`, fluxPin.manifest, fluxPin.sha256);
			const file = join(record.dir, "flux.yaml");
			await writeFile(file, fluxManifest(await readFile(manifest, "utf8"), owner));
			await apply(file);
			await kubectl(["wait", "--for=condition=Established", "customresourcedefinition", "-l", "app.kubernetes.io/part-of=flux", "--timeout=60s"]);
			await Promise.all(fluxControllers.map((name) => kubectl(["rollout", "status", `deployment/${name}`, "-n", fluxNamespace, "--timeout=240s"])));
		},
	};
}

export const recoveryLabAssets = {
	flux: { version: fluxPin.version, sha256: fluxPin.sha256, controllers: fluxPin.controllers },
	gitHttpd: httpdPins,
};
