//! Renders the KubeCove Helm chart and reads what the server would run with.
import { resolve } from "node:path";
import { parseAllDocuments } from "yaml";
import { run } from "./api-server";

export const CHART = resolve(import.meta.dir, "../../deploy/helm/kubecove");

export function chartValues(issuer: string, ...extra: string[]): string[] {
	return ["image.tag=test", "tls.secretName=tls", "publicOrigin=https://localhost:8443", `oidc.issuer=${issuer}`, "oidc.clientId=kubecove", ...extra];
}

export async function renderChart(namespace: string, kubeVersion: string, values: string[]): Promise<string> {
	return run(["helm", "template", "kubecove", CHART, "--namespace", namespace, "--kube-version", kubeVersion, ...values.flatMap((value) => ["--set", value])]);
}

/** The Deployment's server arguments. */
export function serverArguments(manifests: string): string[] {
	for (const document of parseAllDocuments(manifests)) {
		if (document.get("kind") !== "Deployment") continue;
		const args = document.getIn(["spec", "template", "spec", "containers", 0, "args"]);
		const list: unknown = JSON.parse(JSON.stringify(args));
		if (Array.isArray(list)) return list.map(String);
	}
	throw new Error("the chart rendered no Deployment arguments");
}
