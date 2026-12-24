import { messageFromError } from "@/lib/error-redaction";
import { isAppError } from "@/lib/tauri";
import type { PathFinding, RequestPath, ResourceSummary } from "@/lib/types";

/** What one copy's path read came to. */
export type PathSideRead =
	| { kind: "loading" }
	| { kind: "failed"; message: string }
	| { kind: "read"; path: RequestPath };

export interface PathDifference {
	label: string;
	left: string;
	right: string;
}

export interface PathComparison {
	headline: string;
	differences: PathDifference[];
}

const ABSENT = "Not on this path";
const REPLIED_OTHER = "The reply describes another object, so it is not shown.";

export function pathSideFailure<Reason>(reason: Reason): PathSideRead {
	const kind = isAppError(reason) ? reason.kind : undefined;
	const message = kind === "forbidden" ? "Access denied. You have no permission to read this copy."
		: kind === "notFound" ? "Not found. This copy was deleted or replaced."
			: kind === "cancelled" ? "The read was cancelled. Compare again to read this copy."
				: `The read failed: ${messageFromError(reason)}`;
	return { kind: "failed", message };
}

/** Accepts a path only for the copy it was requested for. */
export function pathSideRead(row: ResourceSummary, path: RequestPath): PathSideRead {
	const same = path.clusterContext === row.cluster && path.kind === row.kind && path.namespace === row.namespace && path.name === row.name;
	return same && !(row.uid && path.uid !== row.uid) ? { kind: "read", path } : { kind: "failed", message: REPLIED_OTHER };
}

/** The outcome of each copy, as its own details state it. An Ingress has one for each route. */
export function pathOutcome(path: RequestPath): string[] {
	return path.kind === "Ingress" ? path.routes.map((route) => `${route.label}: ${route.finding?.message ?? route.clear ?? route.backend}`)
		: path.services.flatMap(({ summary, findings }) => [summary, ...findings.map(({ message }) => message)]);
}

function parts(path: RequestPath): Map<string, string> {
	const routes = path.routes.map((route): [string, string] => [route.label, route.backend]);
	const steps = path.services.flatMap(({ service, serviceType, steps }) => {
		const prefix = path.kind === "Ingress" ? `${service.name}: ` : "";
		return [["Service type", serviceType], ...steps.map(({ label, value }) => [label, value])]
			.map(([label, value]): [string, string] => [`${prefix}${label}`, value]);
	});
	return new Map([...routes, ...steps]);
}

/** Whether a read behind this path failed, was cut short or was left out. */
function incomplete(path: RequestPath): boolean {
	const unverified = (finding: PathFinding | null) => finding?.severity === "unverified";
	return path.omittedRoutes + path.omittedServices > 0 || path.routes.some((route) => unverified(route.finding)) ||
		path.services.some(({ findings }) => findings.some(unverified));
}

/** Compares configured parts and observed endpoint state. It says nothing about traffic. */
export function comparePaths(left: PathSideRead, right: PathSideRead): PathComparison | null {
	if (left.kind === "loading" || right.kind === "loading") return null;
	if (left.kind === "failed" || right.kind === "failed") return { headline: "The paths were not compared. One or both copies could not be read.", differences: [] };
	const [ours, theirs] = [parts(left.path), parts(right.path)];
	const differences = [...new Set([...ours.keys(), ...theirs.keys()])].flatMap((label) => {
		const [a, b] = [ours.get(label) ?? ABSENT, theirs.get(label) ?? ABSENT];
		return a === b ? [] : [{ label, left: a, right: b }];
	});
	const count = differences.length;
	const result = count === 0 ? "No difference found on the configured path." : `${count} ${count === 1 ? "part" : "parts"} of the configured path ${count === 1 ? "differs" : "differ"}.`;
	const gap = incomplete(left.path) || incomplete(right.path) ? " Some parts could not be read, so more can differ." : "";
	return { headline: result + gap, differences };
}
