import { describe, expect, test } from "bun:test";
import type { DeliveryListFacts, DeliveryProblem } from "@/lib/delivery-list-types";
import { argoApps } from "@/lib/tauri-dev-mock-gitops-data";
import {
	DELIVERY_ROW_LIMIT,
	contextCoverage,
	coverageHeadline,
	cutNotice,
	deliveryEntries,
	deliveryFacts,
	deliveryRows,
	ownerLabel,
	type ContextDeliveries,
	type DeliveryRead,
} from "./delivery-list";

function facts(problem: DeliveryProblem): DeliveryListFacts {
	return {
		problem, reason: "", readiness: "", suspension: "", freshness: "No newer spec seen",
	};
}
function read(names: [string, DeliveryProblem][], extra: Partial<DeliveryRead> = {}): DeliveryRead {
	return {
		label: "Applications", pending: false, error: null, readAt: 1000,
		items: names.map(([name, problem]) => ({ type: "argoApp", item: { ...argoApps[0], project: "payments", name, uid: `uid-${name}`, delivery: facts(problem) } })),
		...extra,
	};
}
const context = (name: string, reads: DeliveryRead[], absent: ContextDeliveries["absent"] = []): ContextDeliveries => ({ context: name, reads, absent });
const labels = (contexts: ContextDeliveries[], grouping: "problem" | "context" | "owner") =>
	deliveryEntries(deliveryRows(contexts), grouping, contexts.map((item) => item.context)).flatMap((entry) => entry.type === "group" ? [`${entry.label} ${entry.count}`] : []);

describe("delivery list coverage", () => {
	test("a denied read is a gap, not an empty context, and keeps the other context's rows", () => {
		const contexts = [context("dev", [read([["shop", "held"]])]), context("prod", [read([], { error: "forbidden", readAt: 0 })], ["Flux"])];
		const coverage = contexts.map(contextCoverage);
		expect(coverage[1]).toMatchObject({ state: "incomplete", gaps: ["Applications: forbidden"] });
		expect(coverageHeadline(coverage)).toEqual({ complete: false, text: "Incomplete list: 1 of 2 contexts could not be read completely." });
		expect(deliveryRows(contexts).map((row) => row.name)).toEqual(["shop"]);
	});

	test("a context that still loads leaves the list incomplete without holding back rows", () => {
		const contexts = [context("dev", [read([["shop", "held"]])]), context("prod", [read([], { pending: true, readAt: 0 })])];
		expect(coverageHeadline(contexts.map(contextCoverage))).toEqual({ complete: false, text: "Incomplete list: 1 of 2 contexts still loading." });
		expect(deliveryRows(contexts)).toHaveLength(1);
	});

	test("rows kept after a failed refresh say so in the row and in the coverage", () => {
		const contexts = [context("dev", [read([["shop", "noneReported"]], { error: "connection refused" })])];
		expect(contextCoverage(contexts[0]).gaps).toEqual(["Applications: connection refused (showing 1 from an earlier read)"]);
		expect(deliveryRows(contexts)[0].facts.freshness).toBe("Earlier read, last refresh failed. No newer spec seen");
	});

	test("absent providers are named, and one absent provider does not hide the other", () => {
		expect(contextCoverage(context("dev", [], ["Argo CD", "Flux"])).summary).toBe("Argo CD and Flux not found");
		expect(contextCoverage(context("dev", [read([])], ["Flux"])).summary).toBe("0 deliveries, Flux not found");
	});
});

describe("delivery list rows", () => {
	test("an Application's sync, health and project come from its own row", () => {
		const app = (row: Partial<typeof argoApps[0]>) => {
			const applications = read([]);
			applications.items = [{ type: "argoApp", item: { ...argoApps[0], ...row, delivery: facts("held") } }];
			const [{ facts: shown, kind }] = deliveryRows([context("dev", [applications])]);
			return [...deliveryFacts({ facts: shown, kind }).filter(({ label }) => label === "Sync" || label === "Workload health").map(({ value }) => value), ownerLabel(shown.owner)];
		};
		expect(app({ syncStatus: "OutOfSync", healthStatus: "Degraded", project: "payments" })).toEqual(["OutOfSync", "Degraded", "AppProject payments"]);
		expect(app({ syncStatus: null, healthStatus: "", project: "" })).toEqual(["Not reported", "Not reported", "AppProject default"]);
	});

	test("the same name in two contexts stays two rows, two owners and two targets", () => {
		const contexts = [context("dev", [read([["shop", "held"]])]), context("prod", [read([["shop", "failed"]])])];
		const rows = deliveryRows(contexts);
		expect(rows.map((row) => [row.resource.cluster, row.resource.uid, row.facts.problem])).toEqual([["prod", "uid-shop", "failed"], ["dev", "uid-shop", "held"]]);
		expect(new Set(rows.map((row) => row.key)).size).toBe(2);
		expect(labels(contexts, "owner")).toEqual(["AppProject payments on prod 1", "AppProject payments on dev 1"]);
		expect(labels(contexts, "context")).toEqual(["dev 1", "prod 1"]);
		expect(labels(contexts, "problem")).toEqual(["Failed 1", "Held 1"]);
	});

	test("the limit cuts rows without a problem first and counts what it cut", () => {
		const quiet = Array.from({ length: DELIVERY_ROW_LIMIT + 9 }, (_, index): [string, DeliveryProblem] => [`app-${index}`, "noneReported"]);
		const contexts = [context("dev", [read(quiet)]), context("prod", [read([["broken", "failed"]])])];
		const rows = deliveryRows(contexts);
		expect(rows[0].name).toBe("broken");
		expect(cutNotice(rows)).toBe("Showing the worst 500 of 510 deliveries. Not shown: 10 No problem reported.");
		expect(deliveryEntries(rows, "problem", ["dev", "prod"]).filter((entry) => entry.type === "row")).toHaveLength(DELIVERY_ROW_LIMIT);
	});

	test("a row without facts is unverified", () => {
		const bare = read([]);
		bare.items = [{ type: "argoApp", item: { ...argoApps[0], delivery: undefined } }];
		expect(deliveryRows([context("dev", [bare])])[0].facts.problem).toBe("unverified");
	});
});
