import type { FleetArea, FleetContextReport, FleetDifference, FleetDifferenceState } from "./fleet-types";

// Mirrors `rust/crates/models/src/fleet/compare.rs`, which GPUI uses.

interface Side {
	present: boolean;
	/** Every read behind the row answered, so a missing row is an absence. */
	complete: boolean;
	/** Undefined when one of the workloads has no readable version. */
	versions?: Set<string>;
}

const byText = (left: string, right: string) => (left < right ? -1 : left > right ? 1 : 0);
const text = (side: Side) => (side.versions?.size ? [...side.versions].sort(byText).join(", ") : undefined);

/** Whether `other` runs a version that `side` certainly lacks. An incomplete side could run it where nobody read. */
const lacks = (side: Side, own: Set<string>, other: Set<string>) => side.complete && [...other].some((version) => !own.has(version));

function state(baseline: Side, context: Side): FleetDifferenceState {
	if (baseline.present && context.present) {
		const [left, right] = [baseline.versions, context.versions];
		if (!left || !right) return "unknown";
		if (lacks(baseline, left, right) || lacks(context, right, left)) return "different";
		return baseline.complete && context.complete ? "same" : "unknown";
	}
	if (baseline.present && context.complete) return "onlyBaseline";
	if (context.present && baseline.complete) return "onlyContext";
	return "unknown";
}

function row(topic: FleetDifference["topic"], label: string, baseline: Side, context: Side): FleetDifference {
	const [left, right] = [text(baseline), text(context)];
	return { topic, label, ...(left && { baseline: left }), ...(right && { context: right }), state: state(baseline, context) };
}

const isComplete = (report: FleetContextReport, area: FleetArea) =>
	report.coverage.some((entry) => entry.area === area && entry.state === "complete");

function kubernetes({ version }: FleetContextReport): Side {
	// A context always has a version, so a missing one is never an absence.
	return version ? { present: true, complete: true, versions: new Set([version.gitVersion]) } : { present: false, complete: false };
}

function kubelets(report: FleetContextReport): Side {
	const { nodes } = report;
	if (!nodes?.total) return { present: false, complete: false };
	return { present: true, complete: isComplete(report, "nodes"), versions: new Set(nodes.kubeletVersions.map(({ version }) => version)) };
}

function addOns(report: FleetContextReport): Map<string, { name: string; side: Side }> {
	const found = new Map<string, { name: string; side: Side }>();
	const complete = isComplete(report, "workloads");
	for (const { id, name, version } of report.addOns) {
		const entry = found.get(id) ?? { name, side: { present: true, complete, versions: new Set<string>() } };
		found.set(id, entry);
		if (version) entry.side.versions?.add(version);
		else entry.side.versions = undefined;
	}
	return found;
}

/** Compares versions only. Counts depend on what each context runs, so they are not differences. */
export function compareFleet(baseline: FleetContextReport, context: FleetContextReport): FleetDifference[] {
	const [left, right] = [addOns(baseline), addOns(context)];
	const absent = (report: FleetContextReport): Side => ({ present: false, complete: isComplete(report, "workloads") });
	return [
		row("kubernetes", "Kubernetes", kubernetes(baseline), kubernetes(context)),
		row("kubelet", "Kubelet", kubelets(baseline), kubelets(context)),
		...[...new Set([...left.keys(), ...right.keys()])].sort(byText).map((id) => {
			const [own, other] = [left.get(id), right.get(id)];
			return row("addOn", (own ?? other)?.name ?? id, own?.side ?? absent(baseline), other?.side ?? absent(context));
		}),
	];
}
