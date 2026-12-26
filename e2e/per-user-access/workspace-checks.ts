//! Each person's saved workspaces against a real API server and the chart's own permissions.
import assert from "node:assert/strict";
import type { MyAccount } from "../../src/lib/account-types";
import type { MyWorkspaceSaved, MyWorkspaces } from "../../src/lib/my-workspace-types";
import type { JsonObject } from "../../src/lib/types";
import { ADMIN_TOKEN } from "./api-server";
import { type Context, launch } from "./server-checks";

export async function checkWorkspaces(context: Context): Promise<string> {
	const namespace = "srv-workspaces";
	const { api } = context;
	const path = `/apis/kubecove.io/v1alpha1/namespaces/${namespace}/workspaces`;
	const server = await launch(context, namespace, (args) => args, []);
	try {
		assert.equal(server.child.exitCode, null, "the server starts");
		const open = async (sub: string) => server.open(await server.signIn({ sub, groups: ["developers"] }));
		const [laptop, phone, bo] = [await open("anna"), await open("anna"), await open("bo")];
		const userName = (await laptop.call<MyAccount>("get_my_account")).user?.userName;
		// The API server can be ready while the newly applied Workspace CRD still initializes.
		// Probe storage before exercising the first save. Never replay a write in this test.
		for (let attempt = 0; ; attempt++) {
			const probe = await api.request(ADMIN_TOKEN, "GET", path);
			if (probe.status !== 429 || !probe.message.includes("storage is (re)initializing") || attempt === 5) {
				assert.equal(probe.status, 200, probe.message);
				break;
			}
			await Bun.sleep(1000);
		}
		const save = (session: typeof laptop, base: JsonObject | null, document: JsonObject) => session.call<MyWorkspaceSaved>("save_my_workspace", { update: { id: "w1", base, document } });

		const original = { id: "w1", name: "Payments", scope: { clusterContext: "in-cluster", namespaces: [] }, unknownField: { kept: [1, null, "ü"] } };
		assert.deepEqual(await save(laptop, null, original), { outcome: "saved", document: original }, "Kubernetes keeps every field");
		assert.deepEqual(await phone.call<MyWorkspaces>("list_my_workspaces"), { available: true, workspaces: [{ id: "w1", document: original }] });
		assert.deepEqual(await bo.call<MyWorkspaces>("list_my_workspaces"), { available: true, workspaces: [] });

		const renamed = { ...original, name: "Billing" };
		assert.equal((await save(laptop, original, renamed)).outcome, "saved");
		assert.deepEqual(await save(phone, original, { ...original, portForwards: [] }), { outcome: "saved", document: { ...renamed, portForwards: [] } });
		assert.equal((await save(phone, original, { ...original, name: "Checkout" })).outcome, "conflict");
		assert.equal((await save(bo, original, renamed)).outcome, "deleted", "another person's ID is not reachable");
		await bo.call("delete_my_workspace", { id: "w1" });

		const list: { items: { metadata: { name: string; ownerReferences: JsonObject[]; managedFields: JsonObject[] } }[] } = JSON.parse((await api.request(ADMIN_TOKEN, "GET", path)).message);
		const [item] = list.items;
		assert.equal(item.metadata.ownerReferences[0].name, userName);
		assert.ok(!JSON.stringify(item.metadata.managedFields).includes("f:scope"), "managedFields do not repeat the document");
		const patch = (spec: JsonObject) => api.request(ADMIN_TOKEN, "PATCH", `${path}/${item.metadata.name}`, { spec });
		assert.equal((await patch({ user: `u-${"0".repeat(32)}` })).status, 422, "the owner cannot change");
		assert.equal((await patch({ id: "w2" })).status, 422, "the ID cannot change");
		const own = await api.serviceAccountToken(namespace, "kubecove");
		assert.equal((await api.request(own, "GET", "/apis/kubecove.io/v1alpha1/namespaces/default/workspaces")).status, 403, "only in KubeCove's namespace");
		assert.equal((await api.request(ADMIN_TOKEN, "GET", path, undefined, { user: "someone", groups: ["developers"] })).status, 403, "people have no direct access");

		const base = { ...renamed, portForwards: [] };
		const pinned = [{ kind: "Deployment", name: "payments" }];
		const recent = [{ kind: "Pod", name: "billing" }];
		const edits = await Promise.all([
			save(laptop, base, { ...base, name: "Accounts", entryPoints: { pinned, recent: [] } }),
			save(phone, base, { ...base, scope: { ...original.scope, namespaces: ["billing"] }, entryPoints: { pinned: [], recent } }),
		]);
		assert.deepEqual(edits.map((edit) => edit.outcome), ["saved", "saved"]);
		const merged = { ...base, name: "Accounts", scope: { ...original.scope, namespaces: ["billing"] }, entryPoints: { pinned, recent } };
		assert.deepEqual(await laptop.call<MyWorkspaces>("list_my_workspaces"), { available: true, workspaces: [{ id: "w1", document: merged }] });
		const competing = await Promise.all([
			save(laptop, merged, { ...merged, name: "Laptop" }),
			save(phone, merged, { ...merged, name: "Phone" }),
		]);
		assert.deepEqual(competing.map((edit) => edit.outcome).sort(), ["conflict", "saved"]);
		const winner = { ...merged, name: competing[0].outcome === "saved" ? "Laptop" : "Phone" };
		assert.deepEqual(await phone.call<MyWorkspaces>("list_my_workspaces"), { available: true, workspaces: [{ id: "w1", document: winner }] });

		await phone.call("delete_my_workspace", { id: "w1" });
		assert.equal((await save(laptop, renamed, original)).outcome, "deleted");
		return "server, workspaces: shared by one person's sessions, merged, kept from others, schema and permissions";
	} finally {
		await server.stop();
	}
}
