import type { DeliveryBlocker, DeliveryTrace } from "@/lib/delivery-types";
import type { FluxAutomationTrace, FluxTraceObject } from "@/lib/flux-automation-types";
import { type GatewayInspection, inspectionSections } from "@/lib/gateway-inspection";
import type { ProfileCondition, ProfileLinkState, ResourceProfile } from "@/lib/profile-types";
import type { RolloutDiagnosis } from "@/lib/rollout-types";
import type { StorageDiagnosis } from "@/lib/storage-diagnosis";
import type { RequestPath } from "@/lib/types";
import type { WorkloadDiagnosis } from "@/lib/workload-diagnosis-types";
import { factFails } from "./flux-automation";
import type { IncidentSignal } from "./helpers";
import type { ImagePullEvidence } from "./pod-image-pull-evidence";

// Which Details section comes first, and which one states a cause that several of them know.
// `rust/gpui/src/inspector/details_tab/composition.rs` makes the same choices.

export const SECTION_TITLES = {
	storage: "Storage diagnosis",
	imagePull: "Image pull evidence",
	diagnosis: "Diagnosis",
	rollout: "Rollout diagnosis",
	requestPath: "Configured path",
	gateway: "Gateway API evidence",
	automation: "Automation path",
	delivery: "Delivery",
	profile: "Profile",
	consumers: "Used by",
} as const;

export type SectionId = keyof typeof SECTION_TITLES;

/** What the reads returned so far. A read that is pending or failed is absent, so it explains nothing. */
export interface DetailsEvidence {
	/** The open object's UID, when it is known. */
	uid?: string;
	storage?: StorageDiagnosis;
	imagePull: ImagePullEvidence[];
	diagnosis?: WorkloadDiagnosis;
	rollout?: RolloutDiagnosis;
	requestPath?: RequestPath;
	gateway?: GatewayInspection;
	automation?: FluxAutomationTrace;
	delivery?: DeliveryTrace;
	/** Null when no profile covers the object. */
	profile?: ResourceProfile | null;
}

/**
 * Nearest the failing object first. Delivery comes after them: a hold explains a delay, not a broken Pod.
 * What uses a source says nothing about the source itself, so that list never explains a problem.
 */
const SECTION_ORDER: SectionId[] = ["storage", "imagePull", "diagnosis", "rollout", "profile", "requestPath", "gateway", "automation", "delivery", "consumers"];

/** What a profile reads as wrong. A denied or unavailable read is a gap, which the section shows wherever it is. */
const BROKEN_LINKS = new Set<ProfileLinkState>(["missing", "replaced", "unowned"]);

/** The profile shows a value for an earlier generation as neutral, so it is no current problem. */
const needsAttention = ({ tone, stale }: ProfileCondition) => tone === "attention" && !stale;

const objectFails = ({ facts }: FluxTraceObject) => facts.some(factFails);

const rolloutFails = ({ rollout }: DetailsEvidence) =>
	Boolean(rollout && (rollout.state === "stuck" || rollout.state === "unavailable" || rollout.failures.length > 0));

const PROBLEMS = {
	storage: ({ storage }) => Boolean(storage?.claims.some(({ phase, findings }) =>
		// A claim that waits for the Pod to be scheduled is an effect of the Pod's problem, not its cause.
		findings.some(({ severity, next }) => severity === "error" || (severity === "warning" && phase !== "Bound" && next?.kind !== "Pod")))),
	// A debug container someone attached does not stop the Pod's own ones.
	imagePull: ({ imagePull }) => imagePull.some(({ containerType }) => containerType !== "ephemeral"),
	diagnosis: ({ diagnosis }) => {
		if (!diagnosis) return false;
		const { scheduling, creation, job, cronJob } = diagnosis;
		const lastRun = cronJob?.runs[0];
		return Boolean((scheduling && !scheduling.node) || creation || (job && (job.state === "failed" || job.failed > 0)) ||
			(lastRun && (lastRun.state === "failed" || lastRun.failed > 0)));
	},
	rollout: rolloutFails,
	requestPath: ({ requestPath }) => Boolean(requestPath && [
		...requestPath.routes.map((route) => route.finding),
		...requestPath.services.flatMap((service) => service.findings),
	].some((finding) => finding?.severity === "break" || finding?.severity === "warning")),
	gateway: ({ gateway }) => Boolean(gateway && inspectionSections(gateway).some((section) =>
		section.cards.some(({ verdict }) => verdict?.tone === "error" || verdict?.tone === "warning"))),
	automation: ({ automation }) => Boolean(automation && (
		automation.imagePaths.some(({ steps, objects }) => steps.some(({ state }) => state === "notDone") || objects.some(objectFails)) ||
		automation.notification.some(objectFails))),
	delivery: ({ delivery }) => delivery?.state === "failed" || delivery?.state === "blocked" || delivery?.state === "held",
	profile: ({ profile }) => Boolean(profile && (
		profile.conditions.some(needsAttention) || profile.links.some(({ state }) => BROKEN_LINKS.has(state)))),
	consumers: () => false,
} satisfies Record<SectionId, (evidence: DetailsEvidence) => boolean>;

/** Sections that explain a current problem, then the incident summary, then the rest. */
export function sectionOrder(evidence: DetailsEvidence): (SectionId | "incident")[] {
	const explains = (id: SectionId) => PROBLEMS[id](evidence);
	return [...SECTION_ORDER.filter(explains), "incident", ...SECTION_ORDER.filter((id) => !explains(id))];
}

/** The section of the open object itself that quotes exactly `message`, so another one can point to it. */
export function sectionStating({ diagnosis, imagePull }: DetailsEvidence, message: string): SectionId | undefined {
	const { scheduling, creation } = diagnosis ?? {};
	const quoted = [scheduling, creation].flatMap((report) => report ? [report.condition?.message, ...report.events.map((event) => event.message)] : []);
	if (quoted.includes(message)) return "diagnosis";
	return imagePull.some((item) => item.message === message) ? "imagePull" : undefined;
}

/**
 * Whether Rollout diagnosis states this delivery blocker's cause. Only the same field of the same
 * object counts. Two sections that report different reasons disagree, and both keep their text.
 */
export function rolloutStates(evidence: DetailsEvidence, blocker: DeliveryBlocker): boolean {
	const { rollout } = evidence;
	if (blocker.kind !== "rollout" || !rollout || !rolloutFails(evidence)) return false;
	return blocker.evidence.some(({ object, field }) =>
		(field === "status.conditions[Progressing]" && Boolean(object.uid) && object.uid === rollout.deployment?.uid &&
			rollout.conditions.some((condition) => condition.conditionType === "Progressing" && condition.reason === "ProgressDeadlineExceeded")) ||
		rollout.failures.some(({ container, initContainer, reason, pods }) =>
			field === `status.${initContainer ? "initContainerStatuses" : "containerStatuses"}[${container}].state` &&
			blocker.message.endsWith(` reports ${reason}`) && pods.some((pod) => pod.uid === object.uid)));
}

/** The incident signals that no section above the summary already states. */
export function unexplainedSignals(evidence: DetailsEvidence, signals: IncidentSignal[]): IncidentSignal[] {
	const { uid, diagnosis, rollout, profile } = evidence;
	const conditions = [
		...(PROBLEMS.diagnosis(evidence) ? [diagnosis?.scheduling, diagnosis?.creation, diagnosis?.job].flatMap((report) => report?.condition ?? []) : []),
		// The rollout's conditions are its Deployment's. A Pod can report the same words for its own reason.
		...(uid && rollout?.deployment?.uid === uid && PROBLEMS.rollout(evidence) ? rollout.conditions : []),
		// The conditions a profile shows are always the open object's own.
		...(PROBLEMS.profile(evidence) ? profile?.conditions.filter(needsAttention).map(({ type, ...rest }) => ({ conditionType: type, ...rest })) ?? [] : []),
	].map(({ conditionType, status, reason }) => `${conditionType}=${status}${reason ? ` · ${reason}` : ""}`);
	// The sections and the signals come from separate reads, so they can report different states.
	const statesCondition = ({ source, value }: IncidentSignal) =>
		source === "condition" && conditions.some((condition) => value === condition || value.startsWith(`${condition} · since `));
	// An ephemeral container's failed pull alone keeps its evidence below the summary.
	const pulls = PROBLEMS.imagePull(evidence) ? evidence.imagePull : [];
	const waiting = new Set(pulls.map(({ container }) => `container:${container}:waiting`));
	// Only the same words about the same container of the open Pod. The rollout lists the Pods of the newest revision.
	const quoted = new Set(PROBLEMS.rollout(evidence) ? rollout?.failures.filter(({ pods }) => pods.some((pod) => pod.uid === uid)).map(({ container, reason, message }) => `container:${container}:waiting ${reason} · ${message}`) : []);
	return signals.filter((signal) => {
		const { id, value } = signal;
		return !statesCondition(signal) && !waiting.has(id) && !quoted.has(`${id} ${value}`) && !(id === "status" && pulls.some(({ reason }) => reason === value));
	});
}
