import type { ProfileCondition, ProfileLink, ProfileObject, ResourceProfile } from "./profile-types";
import type { MockArgs } from "./tauri-dev-mock-contract";
import { mockHealthAssessment, now, res } from "./tauri-dev-mock-data";
import { isCrdRemoved, profileCatalog, profileOf } from "./tauri-dev-mock-resource-profiles";
import type { ResourceSummary } from "./types";

// Resource profiles for existing mock workloads and the objects that lead to them
// (`e2e/parity/scenarios/resource-profiles.json`). Texts read as `commands/profiles` writes them.

const KEDA = "keda.sh/v1alpha1";
const CERT_MANAGER = "cert-manager.io/v1";
const QUEUES = "queues.example.test/v1";

type Shown = Partial<ResourceProfile> & Pick<ResourceProfile, "title">;

function profiles(cluster: string): Map<string, Shown> {
	const ref = (apiVersion: string, kind: string, namespace: string | undefined, name: string, uid?: string, plural?: string): ProfileObject =>
		({ cluster, apiVersion, kind, name, ...(namespace && { namespace }), ...(uid && { uid }), ...(plural && { plural }) });
	const scaler = (name: string, namespace: string, apiVersion = KEDA) =>
		ref(apiVersion, "ScaledObject", namespace, name, `mock-uid-scaledobject-${name}`, "scaledobjects");
	const certificate = ref(CERT_MANAGER, "Certificate", "todo", "todo-web-tls", "mock-uid-certificate-todo", "certificates");
	const found = (label: string, object: ProfileObject, message?: string, condition?: ProfileCondition): ProfileLink =>
		({ label, object, state: "found", ...(message && { message }), ...(condition && { condition }) });
	const scalerReady: ProfileCondition = { type: "Ready", status: "True", tone: "good", reason: "ScaledObjectReady", message: "ScaledObject is defined correctly and is ready for scaling" };
	const certificateReady: ProfileCondition = { type: "Ready", status: "True", tone: "good", reason: "Ready", message: "Certificate is up to date and has not expired", stale: true };
	const certificateFailed: ProfileCondition = { type: "Ready", status: "False", tone: "attention", reason: "DoesNotExist", message: "Issuing certificate as Secret does not exist" };
	const queueConnected: ProfileCondition = { type: "Connected", status: "True", tone: "good" };
	const dashboards = "opensearch-dashboards";
	const related = "Related objects";
	const keda = "KEDA ScaledObject";

	return new Map<string, Shown>([
		["apps/v1/Deployment/todo/todo-web", {
			title: related,
			links: [
				found("Scaled by", scaler("todo-web", "todo"), undefined, scalerReady),
				found("Certificate", certificate, "for Secret todo-web-tls, mounted here", certificateReady),
			],
		}],
		[`${KEDA}/ScaledObject/todo/todo-web`, {
			title: keda,
			conditions: [
				scalerReady,
				{ type: "Active", status: "False", tone: "neutral", reason: "ScalerNotActive", message: "Scaling is not performed because triggers are not active" },
				{ type: "Fallback", status: "False", tone: "good", reason: "NoFallbackFound" },
				{ type: "Paused", tone: "neutral" },
			],
			facts: [
				{ label: "Minimum replicas", values: [], omitted: 0 },
				{ label: "Maximum replicas", values: [{ text: "12" }], omitted: 0 },
				{ label: "Triggers", values: [{ text: "rabbitmq" }, { text: "cron" }], omitted: 0 },
			],
			links: [
				found("Scale target", ref("apps/v1", "Deployment", "todo", "todo-web", "mock-uid-1")),
				found("Created HPA", ref("autoscaling/v2", "HorizontalPodAutoscaler", "todo", "keda-hpa-todo-web", "mock-uid-hpa-todo-web")),
				{ label: "Trigger authentication", object: ref(KEDA, "TriggerAuthentication", "todo", "todo-queue", undefined, "triggerauthentications"), state: "denied", message: "you have no permission to read this TriggerAuthentication" },
			],
		}],
		[`${CERT_MANAGER}/Certificate/todo/todo-web-tls`, {
			title: "cert-manager Certificate",
			conditions: [
				certificateReady,
				{ type: "Issuing", tone: "neutral" },
			],
			facts: [
				{ label: "DNS names", values: [{ text: "todo.example.test" }, { text: "www.todo.example.test" }], omitted: 0 },
				{ label: "Not before", values: [{ text: "26d", time: "2026-05-15T08:00:00Z" }], omitted: 0 },
				{ label: "Not after", values: [{ text: "in 64d", time: "2026-08-13T08:00:00Z" }], omitted: 0 },
				{ label: "Renewal time", values: [{ text: "in 34d", time: "2026-07-14T08:00:00Z" }], omitted: 0 },
			],
			links: [
				found("Issuer", ref(CERT_MANAGER, "ClusterIssuer", undefined, "letsencrypt", "mock-uid-clusterissuer", "clusterissuers")),
				{ label: "Secret", object: ref("v1", "Secret", "todo", "todo-web-tls"), state: "denied", message: "you have no permission to read this Secret" },
				found("Latest request", ref(CERT_MANAGER, "CertificateRequest", "todo", "todo-web-tls-2", "mock-uid-certificaterequest-2", "certificaterequests")),
			],
		}],
		["apps/v1/Deployment/platform/metrics-gateway", { title: related, links: [found("Scaled by", scaler("metrics-gateway", "platform"), undefined, { ...scalerReady, message: undefined })] }],
		[`${KEDA}/ScaledObject/platform/metrics-gateway`, {
			title: keda,
			conditions: [{ type: "Ready", status: "True", tone: "good", reason: "ScaledObjectReady" }],
			links: [
				{
					label: "Scale target",
					object: ref("apps/v1", "Deployment", "platform", "metrics-gateway", "mock-uid-1"),
					state: "replaced",
					message: "newer than HorizontalPodAutoscaler keda-hpa-metrics-gateway, which was made for an earlier target",
				},
				found("Created HPA", ref("autoscaling/v2", "HorizontalPodAutoscaler", "platform", "keda-hpa-metrics-gateway", "mock-uid-hpa-metrics-gateway")),
			],
		}],
		[`apps/v1/Deployment/opensearch/${dashboards}`, {
			title: related,
			links: [
				found("Certificate", ref(CERT_MANAGER, "Certificate", "opensearch", `${dashboards}-tls`, "mock-uid-certificate-dashboards", "certificates"), `for Secret ${dashboards}-tls, mounted here`, certificateFailed),
				found("Consumes", ref(QUEUES, "Queue", "opensearch", "index-jobs", "mock-uid-queue", "queues"), undefined, queueConnected),
			],
		}],
		[`${CERT_MANAGER}/Certificate/opensearch/${dashboards}-tls`, {
			title: "cert-manager Certificate",
			conditions: [certificateFailed, { type: "Issuing", status: "True", tone: "neutral", reason: "DoesNotExist" }],
			links: [{ label: "Secret", object: ref("v1", "Secret", "opensearch", `${dashboards}-tls`), state: "missing", message: "this Secret does not exist" }],
		}],
		[`${QUEUES}/Queue/opensearch/index-jobs`, {
			title: "Example Queue",
			conditions: [queueConnected],
			facts: [{ label: "Depth", values: [{ text: "7" }], omitted: 0 }],
			links: [found("Consumer", ref("apps/v1", "Deployment", "opensearch", dashboards, "mock-uid-1"))],
		}],
		// The backend links back by the versions it covers. This one stands for an object of a later
		// version, which the generic view shows.
		["apps/v1/Deployment/tenant-catalog/catalog", {
			title: related,
			links: [found("Scaled by", scaler("catalog", "tenant-catalog", "keda.sh/v2"))],
			notes: ["cert-manager Certificate not checked: you have no permission to list certificates."],
		}],
		["keda.sh/v2/ScaledObject/tenant-catalog/catalog", {
			title: keda,
			fallback: `Showing the generic view: this profile covers ${KEDA}, not keda.sh/v2.`,
		}],
	]);
}

/** `apiVersion/Kind/namespace/name` of every object in `mock-dev` with a profile, for the GPUI fixture export. */
export const scriptedProfiles = (): string[] => [...profiles("mock-dev").keys()];

export function resourceProfileMock({ clusterContext = "mock-dev", target }: MockArgs): ResourceProfile | null {
	const shown = clusterContext === "mock-dev" && target
		? profiles(clusterContext).get(`${target.apiVersion}/${target.kind}/${target.namespace}/${target.name}`)
		: undefined;
	if (!shown || !target) return null;
	const profile: ResourceProfile = { readAt: now, conditions: [], facts: [], links: [], notes: [], ...shown };
	const disabled = "disabled" in target ? target.disabled ?? [] : [];
	const { apiVersion = "", kind } = target;
	const own = profileOf(apiVersion, kind);
	if (own) {
		if (disabled.includes(own.id)) return null;
		if (!isCrdRemoved(own.id)) return profile;
		const fallback = `Showing the generic view: this cluster does not serve ${apiVersion} ${kind}.`;
		return { ...profile, conditions: [], facts: [], links: [], fallback };
	}
	const hidden = profileCatalog.filter(({ id }) => disabled.includes(id) || isCrdRemoved(id));
	const links = profile.links.filter(({ object }) => !hidden.some((other) => object && other === profileOf(object.apiVersion, object.kind)));
	const notes = profile.notes.filter((note) => !hidden.some(({ title }) => note.startsWith(title)));
	return links.length || notes.length ? { ...profile, links, notes } : null;
}

const custom = (apiVersion: string, kind: string, plural: string, namespace: string | null, name: string, uid: string): ResourceSummary => {
	const [group, version] = apiVersion.split("/");
	return res(kind, name, namespace, "unknown", undefined, undefined, undefined, "none", {
		apiVersion, group, version, plural, namespaced: namespace !== null, dynamic: true, uid,
		healthAssessment: mockHealthAssessment("notEvaluated", "No health assessment"),
	});
};

/** The HPAs that KEDA creates for the mock ScaledObjects, with KEDA's defaults where the object sets none. */
const kedaHpas = [
	{ namespace: "todo", target: "todo-web", maxReplicas: 12, metric: "s0-rabbitmq-todo" },
	{ namespace: "platform", target: "metrics-gateway", maxReplicas: 100, metric: "s0-cron-metrics-gateway" },
];

/** The document of an HPA in `kedaHpas`, or `undefined` for any other object. */
export function kedaHpaDocument({ apiVersion, kind, name, namespace, uid }: ResourceSummary) {
	const own = kedaHpas.find((hpa) => kind === "HorizontalPodAutoscaler" && namespace === hpa.namespace && name === `keda-hpa-${hpa.target}`);
	return own && {
		apiVersion, kind, metadata: { name, namespace, uid },
		spec: {
			scaleTargetRef: { apiVersion: "apps/v1", kind: "Deployment", name: own.target },
			minReplicas: 1, maxReplicas: own.maxReplicas,
			metrics: [{ type: "External", external: { metric: { name: own.metric }, target: { type: "AverageValue", averageValue: "20" } } }],
		},
		status: { currentReplicas: 1, desiredReplicas: 1 },
	};
}

/** Objects a profile opens that no mock list shows. Their details exist, so no table gains a row. */
export const profileObjects: ResourceSummary[] = [
	custom(KEDA, "ScaledObject", "scaledobjects", "todo", "todo-web", "mock-uid-scaledobject-todo-web"),
	custom(KEDA, "ScaledObject", "scaledobjects", "platform", "metrics-gateway", "mock-uid-scaledobject-metrics-gateway"),
	custom("keda.sh/v2", "ScaledObject", "scaledobjects", "tenant-catalog", "catalog", "mock-uid-scaledobject-catalog"),
	custom(CERT_MANAGER, "Certificate", "certificates", "todo", "todo-web-tls", "mock-uid-certificate-todo"),
	custom(CERT_MANAGER, "Certificate", "certificates", "opensearch", "opensearch-dashboards-tls", "mock-uid-certificate-dashboards"),
	custom(QUEUES, "Queue", "queues", "opensearch", "index-jobs", "mock-uid-queue"),
	custom(CERT_MANAGER, "CertificateRequest", "certificaterequests", "todo", "todo-web-tls-2", "mock-uid-certificaterequest-2"),
	custom(CERT_MANAGER, "ClusterIssuer", "clusterissuers", null, "letsencrypt", "mock-uid-clusterissuer"),
	...kedaHpas.map(({ namespace, target }) =>
		res("HorizontalPodAutoscaler", `keda-hpa-${target}`, namespace, "unknown", undefined, undefined, 0, "none", {
			apiVersion: "autoscaling/v2", uid: `mock-uid-hpa-${target}`, healthAssessment: mockHealthAssessment("notEvaluated", "No health assessment"),
		})),
];
