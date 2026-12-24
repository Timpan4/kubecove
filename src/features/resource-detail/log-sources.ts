import type { LogLineSource, LogSourceSelection, LogSourceState, LogSourceStatus, LogSourcesMessage, ResourceSummary } from "@/lib/types";
import { MAX_RETAINED_LOG_LINES } from "./log-helpers";

export const FOLLOW_ALL: LogSourceSelection = { pods: { mode: "follow", excluded: [] }, excludedContainers: [] };

export const LOG_SOURCE_LABELS = {
	connecting: "connecting",
	streaming: "streaming",
	complete: "read",
	waiting: "not started",
	denied: "denied",
	failed: "failed",
	ended: "ended or cut off",
	left: "Pod gone",
	overLimit: "over the limit",
	excluded: "not included",
	notFollowed: "not followed",
	unverified: "owner not verified",
} satisfies Record<LogSourceStatus, string>;

export interface LogPod {
	name: string;
	uid: string;
	left: boolean;
	included: boolean;
	sources: LogSourceState[];
}

/** Pod names that stand for more than one Pod in this stream. */
export function reusedPodNames(sources: LogSourceState[]): Set<string> {
	const uids = new Map<string, string | undefined>();
	const reused = new Set<string>();
	for (const { podName, podUid } of sources) {
		if (uids.has(podName) && uids.get(podName) !== podUid) reused.add(podName);
		uids.set(podName, podUid);
	}
	return reused;
}

export function logPodLabel(name: string, uid: string | undefined, reused: Set<string>): string {
	return uid && reused.has(name) ? `${name} (${uid.slice(0, 8)})` : name;
}

/** What follows the Pod's name in `logSourceLabel`. A narrow row shortens the name and keeps this. */
export function logSourceSuffix({ podName, podUid, container, restart }: LogLineSource, reused: Set<string>): string {
	const uid = logPodLabel(podName, podUid, reused).slice(podName.length);
	return (container ? `${uid}/${container}` : uid) + (restart ? `#${restart}` : "");
}

export function logSourceLabel(source: LogLineSource, reused: Set<string>): string {
	return source.podName + logSourceSuffix(source, reused);
}

/** The exact stream a line came from. Names are reused and containers restart. */
export function logSourceIdentity({ cluster, namespace }: ResourceSummary, { podName, podUid, container, restart }: LogLineSource): string {
	const path = [cluster, namespace, podName, container].filter(Boolean).join(" / ");
	return [path, podUid && `Pod UID ${podUid}`, restart !== undefined && `Restart ${restart}`].filter(Boolean).join(" · ");
}

function podIncluded({ pods }: LogSourceSelection, uid: string): boolean {
	return pods.mode === "follow" ? !pods.excluded.includes(uid) : pods.uids.includes(uid);
}

export function logSourceIncluded(selection: LogSourceSelection, source: LogLineSource | undefined): boolean {
	if (source?.container && selection.excludedContainers.includes(source.container)) return false;
	return !source?.podUid || podIncluded(selection, source.podUid);
}

export function logPods(sources: LogSourceState[], selection: LogSourceSelection): LogPod[] {
	const pods = new Map<string, LogPod>();
	for (const source of sources) {
		const uid = source.podUid ?? "";
		const key = `${source.podName}/${uid}`;
		const pod = pods.get(key) ?? { name: source.podName, uid, left: true, included: podIncluded(selection, uid), sources: [] };
		pod.sources.push(source);
		pod.left &&= source.status === "left";
		pods.set(key, pod);
	}
	return [...pods.values()];
}

/** Present Pods with a container the selection reads, and all present Pods. */
export function logPodCounts(report: LogSourcesMessage, selection: LogSourceSelection) {
	const present = report.sources.filter((source) => source.status !== "left");
	const selected = present.filter((source) => logSourceIncluded(selection, source));
	return { selected: logPods(selected, selection).length, total: logPods(present, selection).length };
}

/** The selection leaves out every container of the current Pods, so no line can arrive. */
export function selectsNoLogSource(report: LogSourcesMessage | null, selection: LogSourceSelection): boolean {
	if (!report || report.sources.length === 0) return false;
	const { selected, total } = logPodCounts(report, selection);
	// A followed workload without Pods still waits for its next Pod.
	return selected === 0 && (total > 0 || selection.pods.mode === "pinned");
}

export function toggleLogPod(selection: LogSourceSelection, uid: string): LogSourceSelection {
	const toggled = (uids: string[]) => uids.includes(uid) ? uids.filter((item) => item !== uid) : [...uids, uid];
	const { pods } = selection;
	return {
		...selection,
		pods: pods.mode === "follow" ? { mode: "follow", excluded: toggled(pods.excluded) } : { mode: "pinned", uids: toggled(pods.uids) },
	};
}

export function toggleLogContainer(selection: LogSourceSelection, name: string): LogSourceSelection {
	const names = selection.excludedContainers;
	return { ...selection, excludedContainers: names.includes(name) ? names.filter((item) => item !== name) : [...names, name] };
}

/** Pins the Pods read now, departed ones included so their lines stay, or follows the workload again. */
export function setLogFollow(selection: LogSourceSelection, sources: LogSourceState[], follow: boolean): LogSourceSelection {
	if (follow) return { ...selection, pods: { mode: "follow", excluded: [] } };
	const uids = logPods(sources, selection).filter((pod) => pod.included && pod.uid).map((pod) => pod.uid);
	return { ...selection, pods: { mode: "pinned", uids } };
}

function names(items: string[]): string {
	const unique = [...new Set(items)];
	const more = unique.length - 3;
	return unique.slice(0, 3).join(", ") + (more > 0 ? ` and ${more} more` : "");
}

/** What a log view lacks and how to read it. Empty text shows nothing. */
interface LogNotices {
	problems: string;
	notes: string;
}

const count = (value: number) => value.toLocaleString("en-US");

/** What the view lacks (`problems`) and how to read it (`notes`). GPUI renders the same text. */
export function logSourceNotices(report: LogSourcesMessage | null, dropped: boolean, pausedDrops = 0, time = (value: string) => value, searched?: number): LogNotices {
	const problems: string[] = [];
	const notes: string[] = [];
	const sources = report?.sources ?? [];
	const reused = reusedPodNames(sources);
	const label = ({ podName, podUid, container }: LogSourceState) => logSourceLabel({ podName, podUid, container }, reused);
	const pod = (source: LogSourceState) => logPodLabel(source.podName, source.podUid, reused);
	const add = (list: string[], title: string, matches: LogSourceState[], name = label) => {
		if (matches.length > 0) list.push(`${title}: ${names(matches.map(name))}.`);
	};
	const at = (name: string, when: string | undefined) => when ? `${name} at ${time(when)}` : name;
	const by = (status: LogSourceStatus) => sources.filter((source) => source.status === status);
	add(problems, "Denied", by("denied"));
	add(problems, "Not started", by("waiting"));
	add(problems, "Failed", by("failed"));
	add(problems, "Ended or cut off", by("ended"));
	add(problems, "Lines may be missing", sources.filter((source) => source.gap && source.status === "streaming"), (source) => at(label(source), source.gapAt));
	add(problems, "New Pods not followed", by("notFollowed").filter((source) => source.joined), pod);
	add(problems, "Owner not verified, so not read", by("unverified"), pod);
	add(problems, "Line times differ from arrival", sources.filter((source) => source.clockOffset), (source) => {
		const offset = source.clockOffset ?? 0;
		return `${label(source)} ${count(Math.abs(offset))} s ${offset > 0 ? "ahead" : "behind"}`;
	});
	const over = by("overLimit");
	if (report && over.length > 0) problems.push(`Limit of ${report.limit} parallel streams reached. Not read: ${names(over.map(label))}.`);
	if (report && report.unlisted > 0) problems.push(`${report.unlisted} more sources are not listed.`);
	if (report?.unverified) problems.push(`Matched by labels only, because ${report.unverified}.`);
	add(notes, "Joined", sources.filter((source) => source.joined && !["left", "notFollowed", "unverified"].includes(source.status)), (source) => at(pod(source), source.joinedAt));
	add(notes, "Left", by("left"), pod);
	add(notes, "Not included", [...by("excluded"), ...by("notFollowed").filter((source) => !source.joined)]);
	if (searched !== undefined) notes.push(`Only the newest ${count(searched)} lines per container are searched, so this period can have more.`);
	if (dropped) notes.push(`Only the newest ${count(MAX_RETAINED_LOG_LINES)} lines are kept.`);
	if (pausedDrops > 0) notes.push(`${count(pausedDrops)} ${pausedDrops === 1 ? "line" : "lines"} dropped while paused.`);
	const read = new Set(sources.filter(({ status }) => ["streaming", "complete", "ended", "left"].includes(status)).map(({ podName, podUid }) => podUid ?? podName));
	if (read.size > 1) notes.push("Lines are ordered by timestamp. Order across Pods is approximate.");
	return { problems: problems.join(" "), notes: notes.join(" ") };
}
