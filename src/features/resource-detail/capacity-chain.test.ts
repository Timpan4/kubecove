import { expect, test } from "bun:test";
import { capacityChainMock } from "@/lib/tauri-dev-mock-access-capacity";
import type { WorkloadDiagnosis } from "@/lib/workload-diagnosis-types";
import { capacityView } from "./capacity-chain";

const chain = capacityChainMock({ clusterContext: "mock-dev", kind: "Pod", name: "reports-worker-6c9d7f5b44-tq8zn", namespace: "payments" });
const time = (value: string) => value;
const diagnosis = (constraint: string): WorkloadDiagnosis => ({
	cluster: chain.cluster, readAt: chain.readAt, object: chain.object, owners: [], gaps: [],
	scheduling: { ...chain.pending, events: chain.pending?.events ?? [], requests: chain.requests, claims: [], constraints: [{ label: "Node selector", value: constraint, field: "spec.nodeSelector" }] },
});
const titles = (shown?: WorkloadDiagnosis) => capacityView(chain, shown, time).evidence.map(({ title }) => title);

test("only blocks that Diagnosis shows in full are left to it", () => {
	const stated = capacityView(chain, diagnosis("pool=batch"), time);
	expect(stated.stated).toBe("Scheduler report, Requests of one Pod and Declared constraints are in");
	expect(stated.evidence.map(({ title }) => title)).not.toContain("Declared constraints");
	// The two reads disagree, so both stay visible.
	expect(titles(diagnosis("pool=other"))).toContain("Declared constraints");
	expect(titles()).toContain("Scheduler report");
	expect(capacityView(chain, undefined, time).stated).toBeUndefined();
});

test("a finding about the open object offers no button to open it again", () => {
	expect(capacityView(chain, undefined, time).findings.rows.map(({ open }) => open)).toEqual([undefined, undefined]);
});
