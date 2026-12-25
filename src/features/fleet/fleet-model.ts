import type { StatusTone } from "@/components/status-badge-styles";
import type {
	FleetApi,
	FleetApiEvidence,
	FleetApiReport,
	FleetArea,
	FleetCertificate,
	FleetContextLabels,
	FleetContextReport,
	FleetCoverage,
	FleetDifference,
	FleetFinding,
	FleetOwner,
} from "@/lib/fleet-types";
import { fleetObjectTitle } from "./fleet-objects";

// The texts of the Fleet page. `rust/gpui` shows the same ones.

/** One context's own read. A context without a report has no counts, so nothing can read as zero. */
export type FleetRead<Report> = { context: string } & (
	| { state: "reading" }
	| { state: "failed"; message: string }
	| {
		state: "read";
		report: Report;
		/** A newer read is running, and the report is the one before it. */
		refreshing: boolean;
		/** The running read is the first that lists TLS Secrets. */
		readingTlsSecrets: boolean;
	}
);
export type FleetContextRead = FleetRead<FleetContextReport>;
export type FleetApiRead = FleetRead<FleetApiReport>;

export interface FleetFact {
	label: string;
	value: string;
}

export const NOT_READ = "Not read";

const plural = (count: number, noun: string) => `${count} ${noun}${count === 1 ? "" : "s"}`;
export const contextCount = (count: number) => plural(count, "context");

function coverageOf(report: { coverage: FleetCoverage[] }, area: FleetArea): FleetCoverage | undefined {
	return report.coverage.find((entry) => entry.area === area);
}

/** A read that was not asked for and a kind that is not installed are no gaps. */
function isComplete({ coverage, gaps }: { coverage: FleetCoverage[]; gaps: unknown[] }): boolean {
	return gaps.length === 0 && coverage.every(({ state }) => state !== "partial" && state !== "unavailable");
}

export interface FleetHeadline {
	complete: boolean;
	text: string;
}

export function fleetHeadline(reads: readonly FleetContextRead[]): FleetHeadline {
	const total = contextCount(reads.length);
	const settled = reads.filter((read) => read.state === "failed" || (read.state === "read" && !read.refreshing));
	if (settled.length < reads.length) {
		const answered = settled.filter(({ state }) => state === "read").length;
		return { complete: false, text: `Read ${answered} of ${total}.` };
	}
	const incomplete = reads.filter((read) => read.state !== "read" || !isComplete(read.report)).length;
	return incomplete > 0
		? { complete: false, text: `Incomplete: ${incomplete} of ${total} could not be read completely.` }
		: { complete: true, text: `Read ${total}.` };
}

function workloads(report: FleetContextReport): string {
	const coverage = coverageOf(report, "workloads");
	if (coverage?.known === undefined || (coverage.state !== "complete" && coverage.state !== "partial")) return NOT_READ;
	const { unavailable, unknown } = report.workloads;
	const read = coverage.state === "partial" ? " read" : "";
	return `${unavailable} of ${coverage.known}${read} unavailable${unknown > 0 ? `, ${unknown} unknown` : ""}`;
}

function nodes(report: FleetContextReport): string {
	if (!report.nodes) return NOT_READ;
	const { total, ready, cordoned, underPressure } = report.nodes;
	return [
		`${ready} of ${total}${coverageOf(report, "nodes")?.state === "partial" ? " read" : ""} ready`,
		...(cordoned > 0 ? [`${cordoned} cordoned`] : []),
		...(underPressure > 0 ? [`${underPressure} under pressure`] : []),
	].join(", ");
}

function requests(report: FleetContextReport, name: string): string {
	const entry = report.nodes?.resources.find(({ resource }) => resource === name);
	if (entry?.requested === undefined) return NOT_READ;
	return `${entry.requested} of ${entry.allocatable}${entry.requestedPercent === undefined ? "" : ` (${entry.requestedPercent}%)`}`;
}

function tlsSecrets(report: FleetContextReport): string {
	const coverage = coverageOf(report, "tlsSecrets");
	if (coverage?.state === "notRequested") return "Not read. Ask for them under Certificates.";
	if (coverage?.known === undefined) return NOT_READ;
	if (coverage.state === "complete") return `${coverage.known} read`;
	return coverage.state === "partial" ? `${coverage.known} read, incomplete` : NOT_READ;
}

export function contextFacts(report: FleetContextReport, labels: FleetContextLabels, readingTlsSecrets: boolean): FleetFact[] {
	return [
		{ label: "Kubernetes", value: report.version?.gitVersion ?? NOT_READ },
		{ label: "Workloads", value: workloads(report) },
		{ label: "Nodes", value: nodes(report) },
		{ label: "CPU requests", value: requests(report, "cpu") },
		{ label: "Memory requests", value: requests(report, "memory") },
		{ label: "TLS Secrets", value: readingTlsSecrets ? "Reading" : tlsSecrets(report) },
		...(labels.environment ? [{ label: "Environment", value: labels.environment }] : []),
		...(labels.team ? [{ label: "Team", value: labels.team }] : []),
	];
}

const DIFFERENCES = {
	same: "Same",
	different: "Different",
	onlyBaseline: "Only in the baseline",
	onlyContext: "Only here",
	unknown: "Unknown",
} satisfies Record<FleetDifference["state"], string>;

export function comparisonLine(row: FleetDifference, baseline: FleetContextReport, context: FleetContextReport): string {
	const side = (report: FleetContextReport, version: string | undefined, absent: boolean) => {
		if (version) return version;
		if (absent) return "Not found";
		// An add-on that was found has a row even when its version could not be read.
		return row.topic === "addOn" && report.addOns.some(({ name }) => name === row.label) ? "Unknown version" : NOT_READ;
	};
	const left = side(baseline, row.baseline, row.state === "onlyContext");
	const right = side(context, row.context, row.state === "onlyBaseline");
	return `${row.label}: ${left} → ${right}. ${DIFFERENCES[row.state]}`;
}

export const FLEET_GROUPINGS = [
	{ value: "none", label: "None" },
	{ value: "environment", label: "Environment" },
	{ value: "team", label: "Team" },
] as const;
export type FleetGrouping = (typeof FLEET_GROUPINGS)[number]["value"];

export interface FleetGroup {
	/** Apart from every label, so a label that reads `No team` is its own group. */
	key: string;
	label: string;
	contexts: string[];
}

/** Groups in the order of their first context, and the contexts without a label last. */
export function fleetGroups(contexts: readonly string[], labels: ReadonlyMap<string, FleetContextLabels>, by: Exclude<FleetGrouping, "none">): FleetGroup[] {
	const groups = new Map<string, FleetGroup>();
	const rest: FleetGroup = { key: "unlabeled", label: `No ${by}`, contexts: [] };
	for (const context of contexts) {
		const label = labels.get(context)?.[by];
		if (!label) {
			rest.contexts.push(context);
			continue;
		}
		const group = groups.get(label) ?? { key: `label:${label}`, label, contexts: [] };
		group.contexts.push(context);
		groups.set(label, group);
	}
	return [...groups.values(), ...(rest.contexts.length > 0 ? [rest] : [])];
}

function ownerText({ kind, namespace, name }: FleetOwner): string {
	return `${kind} ${namespace ? `${namespace}/` : ""}${name}`;
}

/** One object of a list. `state` and `details` follow the object in the accessible name. */
export interface FleetRow {
	key: string;
	object: FleetFinding["object"];
	tone: StatusTone;
	state: string;
	details: string[];
}

export const rowLabel = ({ object, state, details }: FleetRow) => [`Open ${fleetObjectTitle(object)}`, state, ...details].join(" · ");

const reports = (reads: readonly FleetContextRead[]) => reads.flatMap((read) => (read.state === "read" ? [read.report] : []));

/** Critical first, then in the order of the contexts. */
export function findingRows(reads: readonly FleetContextRead[]): FleetRow[] {
	const findings = reports(reads).flatMap((report) => report.findings.map((finding, index) => ({ finding, key: `${report.cluster}:${index}` })));
	const rank = ({ finding }: (typeof findings)[number]) => (finding.severity === "critical" ? 0 : 1);
	return findings.sort((left, right) => rank(left) - rank(right)).map(({ key, finding }) => ({
		key,
		object: finding.object,
		tone: finding.severity === "critical" ? "error" : "warning",
		state: finding.severity === "critical" ? "Critical" : "Warning",
		details: [finding.message, ...(finding.owner ? [ownerText(finding.owner)] : [])],
	}));
}

const CERTIFICATE_STATES = {
	valid: { label: "Valid", tone: "success" },
	expiring: { label: "Expiring", tone: "warning" },
	expired: { label: "Expired", tone: "error" },
	unreadable: { label: "No readable date", tone: "neutral" },
} satisfies Record<FleetCertificate["state"], { label: string; tone: StatusTone }>;

const CERTIFICATE_SOURCES = {
	certManager: "cert-manager",
	caBundle: "CA bundle",
	tlsSecret: "TLS Secret",
} satisfies Record<FleetCertificate["source"], string>;

function endText({ daysLeft, state }: FleetCertificate): string | undefined {
	if (daysLeft === undefined) return undefined;
	if (daysLeft < 0) return `Ended ${plural(-daysLeft, "day")} ago`;
	if (daysLeft === 0) return state === "expired" ? "Ended today" : "Ends today";
	return `Ends in ${plural(daysLeft, "day")}`;
}

/** Soonest end first, and the certificates without a date last. */
export function certificateRows(reads: readonly FleetContextRead[]): FleetRow[] {
	const certificates = reports(reads).flatMap((report) => report.certificates.map((certificate, index) => ({ certificate, key: `${report.cluster}:${index}` })));
	const end = ({ certificate }: (typeof certificates)[number]) => certificate.daysLeft ?? Number.MAX_SAFE_INTEGER;
	return certificates.sort((left, right) => end(left) - end(right)).map(({ key, certificate }) => {
		const { label, tone } = CERTIFICATE_STATES[certificate.state];
		const ends = endText(certificate);
		return {
			key,
			object: certificate.object,
			tone,
			state: label,
			details: [
				...(ends ? [ends] : []),
				CERTIFICATE_SOURCES[certificate.source],
				...(certificate.entry ? [certificate.entry] : []),
				...(certificate.owner ? [ownerText(certificate.owner)] : []),
			],
		};
	});
}

const FINDING_AREAS: FleetArea[] = ["workloads", "nodes", "certificates", "caBundles", "tlsSecrets"];
const CERTIFICATE_AREAS: FleetArea[] = ["certificates", "caBundles", "tlsSecrets"];

function missingNotes(reads: readonly FleetContextRead[], areas: readonly FleetArea[]): string[] {
	const reading = reads.filter(({ state }) => state === "reading").map(({ context }) => context);
	const missing = reads.filter((read) => read.state === "failed" || (read.state === "read" && read.report.coverage.some(
		({ area, state }) => areas.includes(area) && (state === "partial" || state === "unavailable"),
	))).map(({ context }) => context);
	return [
		...(reading.length > 0 ? [`Still reading ${reading.join(", ")}.`] : []),
		...(missing.length > 0 ? [`Not read completely: ${missing.join(", ")}.`] : []),
	];
}

/** What a list of findings cannot say. An empty list with a note is no clean result. */
export const findingNotes = (reads: readonly FleetContextRead[]) => missingNotes(reads, FINDING_AREAS);

export function certificateNotes(reads: readonly FleetContextRead[]): string[] {
	const having = (area: FleetArea, state: FleetCoverage["state"]) => reads
		.filter((read) => read.state === "read" && !read.readingTlsSecrets && coverageOf(read.report, area)?.state === state)
		.map(({ context }) => context);
	const absent = having("certificates", "notInstalled");
	const unasked = having("tlsSecrets", "notRequested");
	return [
		...missingNotes(reads, CERTIFICATE_AREAS),
		...(absent.length > 0 ? [`cert-manager is not installed: ${absent.join(", ")}.`] : []),
		...(unasked.length > 0 ? [`TLS Secrets not read: ${unasked.join(", ")}.`] : []),
	];
}

export function omittedCount(reads: readonly FleetContextRead[], list: "findingsOmitted" | "certificatesOmitted"): number {
	return reports(reads).reduce((sum, report) => sum + report[list], 0);
}

function minor(version: string): number {
	return Number(version.split(".")[1]);
}

export function apiSummary(report: FleetApiReport): string {
	const { apis, targetVersion } = report;
	if (apis.length > 0) {
		return `Kubernetes ${targetVersion} changes ${plural(apis.length, "API version")} that this context serves or has evidence for.`;
	}
	return isComplete(report)
		? `Nothing that Kubernetes ${targetVersion} changes is served or has evidence here.`
		: `Nothing that Kubernetes ${targetVersion} changes was found in what could be read.`;
}

/** Removals after the bundled table are unknown, not absent. */
export function tableNote({ targetVersion, tableVersion }: FleetApiReport): string | undefined {
	return minor(targetVersion) > minor(tableVersion) ? `The bundled table ends at ${tableVersion}, so later removals are not listed.` : undefined;
}

const SERVED = { served: "Served", notServed: "Not served", unknown: "Unknown" } satisfies Record<FleetApi["served"], string>;

export function apiFacts(api: FleetApi, targetVersion: string): FleetFact[] {
	const installed = api.kindInstalled ? "Installed" : "Not installed";
	return [
		{ label: `In ${targetVersion}`, value: api.change === "removed" ? "Removed" : "Deprecated" },
		{ label: "Move to", value: api.replacement ?? "No replacement named" },
		{ label: "API version", value: SERVED[api.served] },
		{ label: "Kind", value: api.kindInstalled === undefined ? "Unknown" : installed },
		{ label: "Stored objects", value: api.storedObjects === undefined ? NOT_READ : `${api.storedObjects}${api.objectsComplete ? "" : " read"}, through any version` },
	];
}

export function evidenceLine({ basis, object, manager, recordedAt }: FleetApiEvidence): string {
	const name = `${object.kind} ${object.namespace ? `${object.namespace}/` : ""}${object.name}`;
	if (basis === "lastApplied") return `${name}: last applied from a manifest with this version`;
	return `${name}: last written through this version${manager ? ` by ${manager}` : ""}${recordedAt ? `, ${recordedAt.slice(0, 10)}` : ""}`;
}

export function evidenceNote(api: FleetApi): string | undefined {
	const omitted = api.evidenceObjects - api.evidence.length;
	if (omitted > 0) return `${plural(omitted, "more object")} with evidence ${omitted === 1 ? "is" : "are"} not listed.`;
	if (api.evidence.length > 0) return undefined;
	return api.objectsComplete && api.storedObjects !== undefined ? "No evidence of use was found." : "No evidence of use was found in what could be read.";
}
