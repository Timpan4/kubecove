import { reconcileRevisionSelection, revisionLabel } from "./deployment-revisions-model";
import type { DeploymentRevision, StatefulSetRevision } from "@/lib/types";

declare function describe(name: string, fn: () => void): void;
declare function test(name: string, fn: () => void): void;
declare function expect<T>(actual: T): {
	toBe<Expected>(expected: Expected): void;
	toEqual<Expected>(expected: Expected): void;
};

function revision(name: string, number?: number): DeploymentRevision {
	return { name, revision: number, podTemplateYaml: `name: ${name}` };
}

describe("deployment revision view model", () => {
	test("keeps any valid pair of distinct revision selections", () => {
		const revisions = [revision("rs-3", 3), revision("rs-2", 2), revision("rs-1", 1)];

		expect(reconcileRevisionSelection(revisions, "rs-2", "rs-1")).toEqual({
			selectedName: "rs-2",
			comparisonName: "rs-1",
		});
	});

	test("replaces missing or duplicate selections with distinct available revisions", () => {
		const revisions = [revision("rs-3", 3), revision("rs-2", 2), revision("rs-1", 1)];

		expect(reconcileRevisionSelection(revisions, "missing", "rs-3")).toEqual({
			selectedName: "rs-3",
			comparisonName: "rs-2",
		});
		expect(reconcileRevisionSelection(revisions, "rs-2", "rs-2")).toEqual({
			selectedName: "rs-2",
			comparisonName: "rs-3",
		});
	});
});

describe("StatefulSet revision comparison", () => {
	const rows: StatefulSetRevision[] = ["12", "11", "10"].map((number) => ({
		name: `ledger-${number}`, revision: number, createdAt: null, images: null,
	}));
	const status = { updateRevision: "ledger-12", currentRevision: "ledger-10" };

	test("compares the named rollout even across intervening and newer revisions", () => {
		expect(reconcileRevisionSelection(rows, null, null, status)).toEqual({
			selectedName: "ledger-12", comparisonName: "ledger-10",
		});
		expect(reconcileRevisionSelection(rows, null, null, { ...status, updateRevision: "ledger-11" })).toEqual({
			selectedName: "ledger-11", comparisonName: "ledger-10",
		});
	});

	test("keeps explicit choices and replaces missing or duplicate choices on refresh", () => {
		expect(reconcileRevisionSelection(rows, "ledger-11", "ledger-12", status)).toEqual({
			selectedName: "ledger-11", comparisonName: "ledger-12",
		});
		expect(reconcileRevisionSelection(rows, "ledger-11", "gone", status)).toEqual({
			selectedName: "ledger-11", comparisonName: "ledger-10",
		});
		expect(reconcileRevisionSelection(rows, null, null, { ...status, currentRevision: "ledger-12" })).toEqual({
			selectedName: "ledger-12", comparisonName: "ledger-11",
		});
		expect(reconcileRevisionSelection(rows.slice(1), null, null, status)).toEqual({
			selectedName: "ledger-11", comparisonName: "ledger-10",
		});
	});

	test("uses names for both null and omitted revision numbers", () => {
		expect(revisionLabel({ name: "ledger", revision: null, createdAt: null, images: null })).toBe("ledger");
		expect(revisionLabel(revision("rs"))).toBe("rs");
	});
});
