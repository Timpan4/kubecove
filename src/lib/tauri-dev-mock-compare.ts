import { withDefinitionIdentity } from "./tauri-dev-mock-gitops-definitions";
import { comparisonReplaced } from "./tauri-dev-mock-shell";
import type { MockArgs } from "./tauri-dev-mock-contract";
import { now } from "./tauri-dev-mock-data";
import type { ResourceSummary } from "./types";

// Details and comparisons must agree with the action preview for these targets.
export function withMockIdentity(row: ResourceSummary): ResourceSummary {
	if (row.namespace === "payments" &&
		((row.kind === "Deployment" && row.name === "payments-api") ||
		 (row.kind === "Pod" && row.name === "payments-api-7d9c9b7f8d-k2r9p"))) {
		return { ...row, uid: "mock-uid-1" };
	}
	return withDefinitionIdentity(row);
}

export function mockCompareSide(args: MockArgs, rows: ResourceSummary[]) {
	if (args.kind === "Secret") {
		throw { kind: "forbidden", message: "Secrets cannot be compared" };
	}
	const row = rows.find((item) =>
		!item.dynamic && item.cluster === args.clusterContext && item.kind === args.kind &&
		item.namespace === (args.namespace ?? null) && item.name === args.name
	);
	if (!row) throw { kind: "notFound", message: "No fixture comparison side" };

	const { cluster, kind, namespace, name } = row;
	const apiVersion = row.apiVersion ?? (kind === "Deployment" ? "apps/v1" : "v1");
	const uid = comparisonReplaced() && name === "payments-api-7d9c9b7f8d-k2r9p" ? "replacement" : withMockIdentity(row).uid || [cluster, apiVersion, kind, namespace, name].join(":");
	const lines = [`apiVersion: ${apiVersion}`, `kind: ${kind}`, "metadata:", `  name: ${name}`];
	if (namespace) lines.push(`  namespace: ${namespace}`);
	if (kind === "Deployment" && namespace === "payments" && name === "payments-api") {
		lines.push("spec:", `  replicas: ${cluster === "admin@solid-k8s" ? 3 : 2}`);
	}
	return { cluster, apiVersion, kind, namespace, name, uid, readAt: now, document: `${lines.join("\n")}\n` };
}
