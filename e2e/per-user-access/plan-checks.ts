//! Multi-object Plans (ADR 0045) run as the signed-in person and never past the end of their access.
import assert from "node:assert/strict";
import type { KubecoveUsers, MyAccount } from "../../src/lib/account-types";
import type { PlanPreview, PlanRequest, PlanRun } from "../../src/lib/plans-types";
import { ADMIN_TOKEN, type ApiServer } from "./api-server";
import { closesSoon, type Session } from "./client";
import { CONTEXT, type Context, launch } from "./server-checks";

const RUN_MS = 30_000;
/** Enough objects that the run still goes on when the person is blocked. */
const MANY = 200;

const configMaps = (namespace: string, names: string[]): PlanRequest => ({
	clusterContext: CONTEXT,
	intent: {
		source: "manifests",
		files: [{ path: "config.yaml", content: names.map((name) => `apiVersion: v1\nkind: ConfigMap\nmetadata: { name: ${name}, namespace: ${namespace} }\ndata: { key: value }\n`).join("---\n") }],
	},
});

export const reviewConfigMaps = (session: Session, namespace: string, names: string[]) =>
	session.call<PlanPreview>("preview_plan", { request: configMaps(namespace, names) });

/** How many ConfigMaps of a Plan exist. */
async function written(api: ApiServer, namespace: string): Promise<number> {
	const listed = await api.request(ADMIN_TOKEN, "GET", `/api/v1/namespaces/${namespace}/configmaps?limit=500`);
	assert.equal(listed.status, 200, listed.message);
	return listed.message.match(/"name":\s*"plan-/g)?.length ?? 0;
}

async function finished(session: Session, started: PlanRun): Promise<PlanRun> {
	const deadline = Date.now() + RUN_MS;
	let run = started;
	while (run.state === "running" || run.state === "stopping") {
		assert.ok(Date.now() < deadline, "the Plan ends");
		await Bun.sleep(100);
		run = await session.call<PlanRun>("get_plan_run", { request: { runId: run.runId } });
	}
	return run;
}

export async function checkPlans(context: Context): Promise<string> {
	const namespace = "srv-plans";
	const { api } = context;
	const server = await launch(context, namespace, (args) => args, []);
	try {
		assert.equal(server.child.exitCode, null, "the server starts");
		const open = async (sub: string, group: string) => server.open(await server.signIn({ sub, groups: [group] }));
		const [admin, viewer] = [await open("admin", "test-admins"), await open("anna", "developers")];

		// The server's own account may write none of this, so each write is the person's.
		const review = await reviewConfigMaps(admin, namespace, ["plan-a", "plan-b"]);
		assert.ok(review.reviewId, review.blockedReason);
		const stolen = await viewer.raw("start_plan", { confirmation: { reviewId: review.reviewId } });
		assert.ok(stolen.status >= 400, "one person cannot confirm another's review");
		const run = await finished(admin, await admin.call<PlanRun>("start_plan", { confirmation: { reviewId: review.reviewId } }));
		assert.deepEqual(run.items.map((item) => item.state), ["applied", "applied"], JSON.stringify(run.items));
		assert.equal(await written(api, namespace), 2);
		assert.deepEqual(await viewer.call<PlanRun[]>("list_plan_runs"), [], "one person does not see another's runs");

		const denied = await reviewConfigMaps(viewer, namespace, ["plan-c"]);
		assert.equal(denied.reviewId, undefined);
		assert.equal(denied.items[0]?.review, "denied");
		assert.match(denied.items[0]?.reason ?? "", /Kubernetes denied/);

		// Blocking a person ends their run between two objects, without a wait for the session.
		const cut = await open("cut", "test-admins");
		const name = (await cut.call<MyAccount>("get_my_account")).user?.userName;
		const { closed } = await cut.connect();
		const many = await reviewConfigMaps(cut, namespace, Array.from({ length: MANY }, (_, index) => `plan-many-${index}`));
		assert.ok(many.reviewId, many.blockedReason);
		await cut.call<PlanRun>("start_plan", { confirmation: { reviewId: many.reviewId } });
		const users = await admin.call<KubecoveUsers>("list_kubecove_users");
		const user = users.users.find((candidate) => candidate.name === name);
		assert.ok(user, "the person is listed");
		const blocked = await admin.raw("update_kubecove_user", { update: { name: user.name, resourceVersion: user.resourceVersion, change: { kind: "block" }, confirmation: user.name } });
		assert.equal(blocked.status, 200, await blocked.clone().text());
		await closesSoon(closed, "blocking during a Plan");
		await Bun.sleep(500);
		const atEnd = await written(api, namespace);
		assert.ok(atEnd < MANY, `the run was cut short, not finished: ${atEnd}`);
		await Bun.sleep(1_500);
		assert.equal(await written(api, namespace), atEnd, "nothing is written after the person is blocked");
		return "server, Plans: written as the person, reviews and runs stay with their session, denied without RBAC, end when the person is blocked";
	} finally {
		await server.stop();
	}
}
