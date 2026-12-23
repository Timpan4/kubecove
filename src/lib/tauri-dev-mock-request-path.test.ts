import { expect, test } from "bun:test";
import { createDevMockTauriClient } from "./tauri-dev-mocks";
import type { RequestPath } from "./request-path-types";
import type { ResourceDetailsFull, ResourceSummary, ResourceTopology } from "./types";

const client = createDevMockTauriClient({ latencyMs: 0 });
const clusterContext = "mock-dev";
const read = (command: string, kind: string, namespace: string, name: string) =>
	client.invoke<ResourceDetailsFull>(command, { clusterContext, kind, namespace, name });

test("an EndpointSlice that a path or the network map links to opens its own details", async () => {
	for (const [namespace, name, pods] of [["payments", "payments-api-mock", 2], ["traefik", "traefik-mock", 0]] as const) {
		for (const command of ["get_dynamic_resource_details", "get_resource_details"]) {
			const { summary, yaml } = await read(command, "EndpointSlice", namespace, name);
			expect(summary).toMatchObject({ kind: "EndpointSlice", namespace, name, cluster: clusterContext });
			expect(yaml).toContain("kind: EndpointSlice");
			expect(yaml.match(/targetRef/g)?.length ?? 0).toBe(pods);
		}
	}
	await expect(read("get_dynamic_resource_details", "EndpointSlice", "payments", "gone-mock")).rejects.toMatchObject({ kind: "notFound" });
});

test("the ExternalName Service agrees with its path and has no EndpointSlice on the map", async () => {
	const target = { clusterContext, kind: "Service", namespace: "platform", name: "metrics-gateway" };
	const path = await client.invoke<RequestPath>("get_request_path", target);
	const rows = await client.invoke<ResourceSummary[]>("list_resources", { clusterContext });
	const row = rows.find((item) => item.kind === target.kind && item.namespace === target.namespace && item.name === target.name);
	expect(path.services[0].serviceType).toBe("ExternalName");
	expect(row?.status).toBe("ExternalName");
	const { nodes, edges } = await client.invoke<ResourceTopology>("list_resource_topology", { clusterContext, namespaces: ["platform"], mode: "networkFlow" });
	expect(nodes.filter((node) => node.kind === "EndpointSlice")).toEqual([]);
	expect(edges).toEqual([]);
});

test("each Ingress route has one outcome, and a clear one names its backend", async () => {
	const { routes } = await client.invoke<RequestPath>("get_request_path", { clusterContext, kind: "Ingress", namespace: "payments", name: "payments-api" });
	expect(routes.map((route) => [route.clear, route.finding?.message])).toEqual([
		["No break found on the path to Service payments/payments-api.", undefined],
		[null, "Service refunds-api does not exist in namespace payments."],
	]);
});
