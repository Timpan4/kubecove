import assert from "node:assert/strict";
import type { FleetApiReport } from "../../src/lib/fleet-types";
import { ADMIN_TOKEN, type ApiServer } from "./api-server";
import type { Session } from "./client";
import { CONTEXT } from "./server-checks";

/** After an upgrade, an old last-applied manifest can outlive the API that accepted it. */
export async function checkRemovedDeviceClassApi(api: ApiServer, admin: Session, viewer: Session) {
	const oldVersion = "resource.k8s.io/v1beta1";
	const currentVersion = "resource.k8s.io/v1";
	const name = "legacy-device";
	const manifest = { apiVersion: oldVersion, kind: "DeviceClass", metadata: { name }, spec: {} };
	const created = await api.request(ADMIN_TOKEN, "POST", `/apis/${currentVersion}/deviceclasses`, {
		...manifest, apiVersion: currentVersion,
		metadata: { name, annotations: { "kubectl.kubernetes.io/last-applied-configuration": JSON.stringify(manifest) } },
	});
	assert.equal(created.status, 201, created.message);

	const report = (session: Session) => session.call<FleetApiReport>("get_fleet_api_compatibility", {
		clusterContext: CONTEXT, namespaces: [], targetVersion: "1.38",
	});
	const visible = await report(admin);
	assert.equal(visible.currentVersion?.gitVersion, `v${api.version}`);
	const entry = visible.apis.find((row) => row.apiVersion === oldVersion && row.kind === manifest.kind);
	assert.ok(entry, "Fleet finds the old manifest through the stable DeviceClass API");
	assert.equal(entry.change, "removed");
	assert.equal(entry.removedIn, "1.38");
	assert.equal(entry.served, "notServed");
	assert.equal(entry.replacement, currentVersion);
	assert.ok(entry.evidence.some((trace) => trace.basis === "lastApplied" && trace.object.name === name));

	const restricted = await report(viewer);
	assert.ok(restricted.gaps.some((gap) => gap.reason === "denied" && gap.permission.includes("deviceclasses")));
	assert.ok(!restricted.apis.some((row) => row.evidence.some((trace) => trace.object.name === name)));
}
