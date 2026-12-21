import { expect, test } from "bun:test";
import { resources } from "@/lib/tauri-dev-mock-data";
import type { DiscoveredResourceKind, ResourceSummary } from "@/lib/types";
import { builtinTarget, resourceKey, targetCatalog } from "./targetCatalog";

const custom: DiscoveredResourceKind = {
	kind: "Deployment", group: "example.org", version: "v1", apiVersion: "example.org/v1",
	plural: "releases", namespaced: true,
};

test("the picker matches every Rust table descriptor, including fallback names without plural", async () => {
	const rust = await Bun.file(new URL("../../../rust/crates/kube/src/commands/builtin_kinds.rs", import.meta.url)).text();
	const table = /const BUILTIN_KINDS:\s*\[BuiltinKind;\s*(\d+)\]\s*=\s*\[([\s\S]*?)\];/.exec(rust);
	if (!table) throw new Error("Cannot read the Rust built-in kind descriptors");
	// Fail if Rust changes the entry shape instead of silently skipping a descriptor.
	const entry = /entry\(\s*"([^"]+)",\s*"([^"]*)",\s*"([^"]+)",\s*"([^"]+)",\s*(true|false),\s*(true|false),\s*(?:true|false),?\s*\),/g;
	const entries = [...table[2].matchAll(entry)];
	expect(table[2].replace(entry, "").trim()).toBe("");
	expect(entries).toHaveLength(Number(table[1]));
	const catalog = targetCatalog("mock-dev", []);
	const listed = entries.filter((match) => match[6] === "true");
	expect(listed.length).toBeGreaterThan(0);
	expect(catalog.resources.size).toBe(listed.length);
	for (const [, kind, group, version, plural, scope] of listed) {
		const namespaced = scope === "true";
		const namespace = namespaced ? "payments" : null;
		const apiVersion = group ? `${group}/${version}` : version;
		expect(catalog.resources.get(resourceKey(group, plural))).toBe(namespaced);
		catalog.add({ cluster: "mock-dev", kind, name: kind, apiVersion, namespace, age: "1d", health: "healthy" });
		expect(catalog.resourceNames(namespace ?? "", group, plural)).toEqual([kind]);
	}
});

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
	catalog.add({ ...deployment, group: "", plural: "services", name: "wrong-core-group" });
	catalog.add({ ...deployment, apiVersion: "example.org/v2", name: "wrong-version" });
	catalog.add({ ...deployment, apiVersion: "apps/v2", name: "wrong-builtin-version" });
	expect(catalog.resources.has("foreign.apps")).toBe(false);
	expect(catalog.resources.get("nodes")).toBe(false);
	expect(catalog.resources.get("deployments.apps")).toBe(true);
	expect(catalog.resourceNames("payments", "", "services")).toEqual([]);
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

test("only autoscaling/v2 resolves as the built-in HorizontalPodAutoscaler", () => {
	const row: ResourceSummary = {
		cluster: "mock-dev", namespace: "payments", kind: "HorizontalPodAutoscaler",
		name: "autoscale-api", apiVersion: "autoscaling/v2", age: "1d", health: "healthy",
	};
	const catalog = targetCatalog("mock-dev", []);
	expect(builtinTarget(row)).toEqual({ plural: "horizontalpodautoscalers", namespaced: true });
	catalog.add(row);
	for (const apiVersion of ["autoscaling/v1", "autoscaling/v2beta2", "example.org/v2"]) {
		const other = { ...row, name: apiVersion, apiVersion };
		expect(builtinTarget(other)).toBeUndefined();
		catalog.add(other);
	}
	expect(catalog.resourceNames("payments", "autoscaling", "horizontalpodautoscalers")).toEqual(["autoscale-api"]);
});
