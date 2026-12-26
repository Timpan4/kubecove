import { afterEach, expect, test } from "bun:test";
import { configureManifestProjects } from "./tauri-dev-mock-manifest-projects";
import { createDevMockTauriClient } from "./tauri-dev-mocks";
import type { ManifestOwnership } from "./manifest-projects-types";
import type { ResourceDetailsFull } from "./types";

afterEach(() => configureManifestProjects("base"));

test("the source that a route opens has its own details", async () => {
	configureManifestProjects("owner-flux");
	const client = createDevMockTauriClient({ latencyMs: 0 });
	const clusterContext = "mock-dev";
	const object = { apiVersion: "apps/v1", kind: "Deployment", namespace: "payments", name: "payments-api", uid: "mock-uid-1" };
	const { routes } = await client.invoke<ManifestOwnership>("resolve_manifest_owner", { request: { clusterContext, object, files: [] } });
	const target = routes.find((route) => route.kind === "owningSource")?.target;
	if (!target) throw new Error("The Flux owner has no route");
	const { kind, namespace, name, apiVersion } = target;
	// An object that the mock does not know gets the details of another object.
	const { summary } = await client.invoke<ResourceDetailsFull>("get_dynamic_resource_details", { clusterContext, resourceKind: { kind }, namespace, name });
	expect(summary).toMatchObject({ cluster: clusterContext, apiVersion, kind, namespace, name });
});
