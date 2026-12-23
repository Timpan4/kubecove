// Browser mocks for PodDisruptionBudget and ResourceQuota. The row and section text is
// what `budget_inventory.rs` projects from the same documents.
import type { HealthAssessment, JsonObject, ResourceDetailSection, ResourceSummary } from "./types";

const notEvaluated: HealthAssessment = { state: "notEvaluated", completeness: "complete", winningSources: [], reasons: [], evidence: [] };

const shared = {
	namespaced: true, cluster: "mock-dev", namespace: "payments", age: "4d",
	health: "unknown", healthAssessment: notEvaluated,
} satisfies Partial<ResourceSummary>;

const budget: ResourceSummary = {
	...shared, kind: "PodDisruptionBudget", apiVersion: "policy/v1", group: "policy", version: "v1",
	plural: "poddisruptionbudgets", name: "protect-api", uid: "mock-payments-pdb",
	status: "0 allowed · 2/2 healthy · min available 2",
};
const quota: ResourceSummary = {
	...shared, kind: "ResourceQuota", apiVersion: "v1", version: "v1",
	plural: "resourcequotas", name: "compute-limits", uid: "mock-payments-quota",
	status: "90% requests.cpu, 1800m of 2 · 75% limits.memory, 1536Mi of 2Gi · 50% pods, 5 of 10 · +1 more · scopes NotTerminating",
};

export const budgetResources = [budget, quota];

const hard = { "limits.memory": "2Gi", pods: "10", "requests.cpu": "2", "requests.memory": "4Gi" };

type BudgetDocument = JsonObject & { metadata: JsonObject; status?: JsonObject };

const fixtures: Array<{ row: ResourceSummary; body: { spec: JsonObject; status: JsonObject }; sections: ResourceDetailSection[] }> = [
	{
		row: budget,
		body: {
			spec: { minAvailable: 2, selector: { matchLabels: { app: "payments-api" } } },
			status: { observedGeneration: 1, disruptionsAllowed: 0, currentHealthy: 2, desiredHealthy: 2, expectedPods: 2 },
		},
		sections: [{
			title: "Disruption budget",
			rows: [
				{ label: "Evictions", value: "Blocked. No healthy Pod can be evicted." },
				{ label: "Min available", value: "2" },
				{ label: "Current healthy", value: "2" },
				{ label: "Desired healthy", value: "2" },
				{ label: "Expected Pods", value: "2" },
				{ label: "Allowed disruptions", value: "0" },
				{ label: "Observed generation", value: "1, spec is 1" },
				{ label: "Unhealthy Pods", value: "IfHealthyBudget (default)" },
				{ label: "Selector", value: "app=payments-api" },
			],
		}],
	},
	{
		row: quota,
		body: {
			spec: { hard, scopes: ["NotTerminating"] },
			status: { hard, used: { "limits.memory": "1536Mi", pods: "5", "requests.cpu": "1800m", "requests.memory": "1Gi" } },
		},
		sections: [
			{ title: "Quota", rows: [{ label: "Highest usage", value: "requests.cpu 90%" }, { label: "Scopes", value: "NotTerminating" }] },
			{
				title: "Used against limits",
				rows: [
					{ label: "requests.cpu", value: "1800m of 2 · 90%" },
					{ label: "limits.memory", value: "1536Mi of 2Gi · 75%" },
					{ label: "pods", value: "5 of 10 · 50%" },
					{ label: "requests.memory", value: "1Gi of 4Gi · 25%" },
				],
			},
		],
	},
];

const fixtureFor = (row: ResourceSummary) => fixtures.find((fixture) => fixture.row.kind === row.kind && fixture.row.name === row.name);

export const budgetSections = (row: ResourceSummary) => fixtureFor(row)?.sections;

/** `clean` leaves out what `normalize_k8s_yaml_value` removes for the Apply clean view. */
export function budgetDocument(row: ResourceSummary, clean = false): BudgetDocument | undefined {
	const fixture = fixtureFor(row);
	if (!fixture) return undefined;
	const { status, ...body } = fixture.body;
	return {
		apiVersion: row.apiVersion, kind: row.kind,
		metadata: { name: row.name, namespace: row.namespace, ...(!clean && { uid: row.uid, generation: 1 }) },
		...body, ...(!clean && { status }),
	};
}
