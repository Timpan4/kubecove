import type { PrinterCell, PrinterColumns } from "./printer-columns";
import { declaredColumnRenamed, declaredColumnsServed } from "./tauri-dev-mock-shell";
import type { ResourceSummary } from "./types";

/** What `additionalPrinterColumns` of the mock Widget CRD declares, as the backend projects it. */
const columns: PrinterColumns = {
	items: [
		{ name: "Replicas", type: "integer", description: "Copies the controller runs" },
		{ name: "Load", type: "number" },
		{ name: "Phase", type: "string" },
		{ name: "Renewed", type: "date" },
		{ name: "Endpoint", type: "string", unavailable: true },
	],
	omitted: 2,
};

function widget(name: string, ageDays: number, cells: (PrinterCell | null)[]): ResourceSummary {
	return {
		cluster: "mock-dev", kind: "Widget", name, namespace: "payments", age: `${ageDays}d`,
		apiVersion: "testing.example.io/v1", group: "testing.example.io", version: "v1", plural: "widgets",
		namespaced: true, dynamic: true, health: "unknown",
		healthAssessment: { state: "notEvaluated", completeness: "complete", winningSources: [], reasons: [], evidence: [] },
		printer: { columns, cells: [...cells, null] },
	};
}

/** Rows whose text order, numeric order and time order all differ, and one without values. */
export const DECLARED_COLUMN_ROWS: ResourceSummary[] = [
	widget("press-alpha", 40, [{ text: "10" }, { text: "2.5" }, { text: "Ready" }, { text: "9d", time: "2026-06-01T08:00:00Z" }]),
	widget("press-beta", 40, [{ text: "9" }, { text: "12.25" }, { text: "WaitingForUpstreamCertificateApproval" }, { text: "30d", time: "2026-05-11T08:00:00Z" }]),
	widget("press-delta", 12, [{ text: "100" }, { text: "-1" }, { text: "Pending…", truncated: true }, { text: "4h", time: "2026-06-10T04:00:00Z" }]),
	widget("press-gamma", 3, [null, null, null, null]),
];

/** The same rows after the definition renamed Replicas. */
export const RENAMED_COLUMN_ROWS: ResourceSummary[] = DECLARED_COLUMN_ROWS.map((row) => ({
	...row,
	printer: { columns: { ...columns, items: columns.items.map((column) => column.name === "Replicas" ? { ...column, name: "Copies" } : column) }, cells: row.printer?.cells ?? [] },
}));

export function declaredColumnRows(cluster: string): ResourceSummary[] {
	if (!declaredColumnsServed() || cluster !== "mock-dev") return [];
	return declaredColumnRenamed() ? RENAMED_COLUMN_ROWS : DECLARED_COLUMN_ROWS;
}
