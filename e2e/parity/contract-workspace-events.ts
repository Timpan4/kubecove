import { type StepParsers, oneOf, strings } from "./contract-values";

export const workspaceEventsSteps = {
	expectWorkspaceEvents: (item) => {
		if (!Array.isArray(item.rows)) throw new Error("Expected workspace event rows");
		return {
			scope: oneOf(["Events in payments", "Cluster Events"], item.scope, "an events scope"),
			state: oneOf(["ready", "filtered", "denied"], item.state, "an events state"),
			rows: item.rows.map((fields) => strings(fields, false)),
		};
	},
} satisfies StepParsers;
