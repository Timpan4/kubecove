import { expect, test } from "bun:test";
import { resources } from "@/lib/tauri-dev-mock-data";
import type { DiscoveredResourceKind, ResourceSummary } from "@/lib/types";
import { targetCatalog } from "./targetCatalog";

const custom: DiscoveredResourceKind = {
	kind: "Deployment", group: "example.org", version: "v1", apiVersion: "example.org/v1",
	plural: "releases", namespaced: true,
};

test("target names require the exact context, namespace, kind and API version even without a plural", () => {
	const deployment = resources.find((row) => row.kind === "Deployment" && row.name === "payments-api");
	if (!deployment) throw new Error("Missing picker fixture");
	expect(deployment.plural).toBeUndefined();
	expect(deployment.namespaced).toBeUndefined();
	const catalog = targetCatalog("mock-dev", [custom]);
	catalog.add(deployment);
	catalog.add({ ...deployment, cluster: "other", name: "foreign", plural: "foreign" });
	catalog.add({ ...deployment, cluster: "other", name: "same-kind-foreign" });
	catalog.add({ ...deployment, namespace: "other", name: "elsewhere" });
	catalog.add({ ...deployment, apiVersion: custom.apiVersion, name: "custom" });
	catalog.add({ ...deployment, apiVersion: custom.apiVersion, group: "apps", plural: "deployments", name: "wrong-group" });
	catalog.add({ ...deployment, apiVersion: "example.org/v2", name: "wrong-version" });
	catalog.add({ ...deployment, apiVersion: "apps/v2", name: "wrong-builtin-version" });
	expect(catalog.resources.has("foreign.apps")).toBe(false);
	expect(catalog.resources.get("nodes")).toBe(false);
	expect(catalog.resources.get("deployments.apps")).toBe(true);
	expect(catalog.resourceNames("payments", "apps", "deployments")).toEqual(["payments-api"]);
	expect(catalog.resourceNames("payments", "example.org", "releases")).toEqual(["custom"]);
});

test("list rows only supply scope for keys missing from discovery", () => {
	const catalog = targetCatalog("mock-dev", [custom]);
	const row: ResourceSummary = {
		kind: custom.kind, apiVersion: custom.apiVersion, plural: custom.plural,
		cluster: "mock-dev", name: "partial", namespace: null, age: "1d", health: "healthy",
	};
	catalog.add(row);
	catalog.add({ ...row, plural: "extras", namespace: "payments" });
	expect(catalog.resources.get("releases.example.org")).toBe(true);
	expect(catalog.resources.get("extras.example.org")).toBe(true);
});
