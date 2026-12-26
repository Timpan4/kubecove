import type {
	DefinitionDifference,
	DefinitionIntent,
	DefinitionPreview,
	DefinitionRequest,
	DefinitionReview,
	DefinitionReviewRequest,
	DefinitionState,
	DefinitionStateRequest,
	DefinitionTarget,
	DefinitionTemplate,
} from "./gitops-definitions-types";
import type { PlanItem, PlanItemOutcome, PlanObjectRef, PlanRun, PlanSelectedObject } from "./plans-types";
import type { MockArgs, MockHandler } from "./tauri-dev-mock-contract";
import { now } from "./tauri-dev-mock-data";
import type { ResourceSummary } from "./types";

// Drafts and reviewed changes of Argo CD and Flux definitions (`e2e/parity/scenarios/gitops-definitions.json`).
// Every answer is a table lookup by subject and state, so `export-gitops-definitions.ts` gives GPUI the same ones.

export const GITOPS_DEFINITION_STATES = [
	"base",
	/** Generators, decryption, substitutions and chart inputs that cannot be evaluated here. */
	"partial",
	/** The project refuses a destination and a kind. */
	"policy-denied",
	/** The target set changes between the preview and the review, or between the review and the start. */
	"changed-before-review",
	"changed-after-review",
	/** The second object of the Plan is refused, so later ones are not started. */
	"partial-failure",
	/** The answer to the first write is lost. */
	"lost-answer",
] as const;
export type GitopsDefinitionMockState = (typeof GITOPS_DEFINITION_STATES)[number];

const ARGO = "argoproj.io/v1alpha1";
const KUSTOMIZE = "kustomize.toolkit.fluxcd.io/v1";
const SOURCE = "source.toolkit.fluxcd.io/v1";
const HELM = "helm.toolkit.fluxcd.io/v2";
const ref = (apiVersion: string, kind: string, namespace: string, name: string): PlanObjectRef => ({ apiVersion, kind, namespace, name });
const application = (name: string) => ref(ARGO, "Application", "argocd", name);
const kustomization = (name: string) => ref(KUSTOMIZE, "Kustomization", "flux-system", name);
const appSet = ref(ARGO, "ApplicationSet", "argocd", "tenant-previews");
const repository = ref(SOURCE, "GitRepository", "flux-system", "platform");
const release = ref(HELM, "HelmRelease", "flux-system", "metrics-gateway");
const title = ({ kind, namespace, name }: PlanObjectRef) => `${kind} ${namespace}/${name}`;
const validation = (message: string) => ({ kind: "validation", message });

/** Rust adds it when a live Application changes or goes, after the errors. */
const controllerPolicy: DefinitionPreview["issues"][number] = { severity: "warning", object: appSet, field: "spec.syncPolicy.applicationsSync", message: "The ApplicationSet controller can have its own policy, which decides instead of the one in the definition. KubeCove does not read it." };

const appSetYaml = (tenants: string[], replicas: number) => `apiVersion: ${ARGO}
kind: ApplicationSet
metadata:
  name: tenant-previews
  namespace: argocd
spec:
  generators:
    - list:
        elements:
${tenants.map((tenant) => `          - tenant: ${tenant}`).join("\n")}
  template:
    metadata:
      name: '{{tenant}}'
    spec:
      project: platform
      source:
        repoURL: https://git.example.test/platform/tenants.git
        path: tenants/{{tenant}}
        targetRevision: main
        helm:
          parameters:
            - name: replicas
              value: "${replicas}"
      destination:
        server: https://kubernetes.default.svc
        namespace: '{{tenant}}'
`;
const childYaml = (tenant: string, replicas: number) => `apiVersion: ${ARGO}
kind: Application
metadata:
  name: ${tenant}
  namespace: argocd
spec:
  project: platform
  source:
    helm:
      parameters:
        - name: replicas
          value: "${replicas}"
`;
const repositoryYaml = (branch: string) => `apiVersion: ${SOURCE}
kind: GitRepository
metadata:
  name: platform
  namespace: flux-system
spec:
  interval: 5m
  url: https://git.example.test/platform/fleet.git
  ref:
    branch: ${branch}
`;
const kustomizationYaml = `apiVersion: ${KUSTOMIZE}
kind: Kustomization
metadata:
  name: platform
  namespace: flux-system
spec:
  interval: 10m
  prune: true
  path: ./clusters/production
  sourceRef:
    kind: GitRepository
    name: platform
`;

export const gitopsDefinitionTemplates: DefinitionTemplate[] = [
	{
		id: "argo-application", label: "Application", provider: "argo",
		files: [{ path: "application.yaml", content: `apiVersion: ${ARGO}\nkind: Application\nmetadata:\n  name: <name>\n  namespace: argocd\nspec:\n  project: <project>\n  source:\n    repoURL: <repository>\n    path: <path>\n    targetRevision: <revision>\n  destination:\n    server: https://kubernetes.default.svc\n    namespace: <namespace>\n` }],
	},
	{ id: "argo-application-set", label: "ApplicationSet", provider: "argo", files: [{ path: "applicationset.yaml", content: appSetYaml(["<tenant>"], 1) }] },
	{ id: "flux-git-kustomization", label: "Git source and Kustomization", provider: "flux", files: [{ path: "gitrepository.yaml", content: repositoryYaml("<branch>") }, { path: "kustomization.yaml", content: kustomizationYaml }] },
];

const definitionStates: Omit<DefinitionState, "target">[] = [
	{ provider: "argo", resourceVersion: "41", route: { kind: "direct", message: "No controller or Git source claims this ApplicationSet." }, files: [{ path: "applicationset-tenant-previews.yaml", content: appSetYaml(["tenant-a", "tenant-b"], 1) }] },
	{ provider: "argo", resourceVersion: "41", route: { kind: "generated", parent: ref(ARGO, "ApplicationSet", "argocd", "tenants"), message: "ApplicationSet argocd/tenants generates this Application and resets a direct edit. Change the ApplicationSet." }, files: [{ path: "application-tenant-catalog.yaml", content: childYaml("tenant-catalog", 1) }] },
	{ provider: "flux", resourceVersion: "41", route: { kind: "direct", message: "No controller or Git source claims this GitRepository." }, files: [{ path: "gitrepository-platform.yaml", content: repositoryYaml("main") }] },
	{ provider: "flux", resourceVersion: "41", route: { kind: "direct", message: "No controller or Git source claims this Kustomization." }, files: [{ path: "kustomization-platform.yaml", content: kustomizationYaml }] },
	{ provider: "flux", resourceVersion: "41", route: { kind: "sourceManaged", parent: kustomization("platform"), source: "https://git.example.test/platform/fleet.git, path ./clusters/production", message: "Kustomization flux-system/platform applies this HelmRelease from Git and overwrites a direct edit. Change it in the source." }, files: [{ path: "helmrelease-metrics-gateway.yaml", content: `apiVersion: ${HELM}\nkind: HelmRelease\nmetadata:\n  name: metrics-gateway\n  namespace: flux-system\n` }] },
	{ provider: "flux", resourceVersion: "41", route: { kind: "generated", parent: ref("fluxcd.controlplane.io/v1", "ResourceSet", "flux-system", "clusters"), message: "ResourceSet flux-system/clusters generates this Kustomization and can reset a direct edit. Change the ResourceSet." }, files: [{ path: "kustomization-infrastructure.yaml", content: kustomizationYaml.replace("name: platform", "name: infrastructure").replace("./clusters/production", "./infrastructure") }] },
];
/** The definitions that can be opened, in the order of `definitionStates`. */
const DEFINITIONS = [appSet, application("tenant-catalog"), repository, kustomization("platform"), release, kustomization("infrastructure")];

export function gitopsDefinitionStateMock(target: PlanSelectedObject): DefinitionState {
	const index = DEFINITIONS.findIndex((item) => item.kind === target.kind && item.name === target.name);
	const found = definitionStates[index];
	return found
		? { ...found, target }
		: { provider: target.apiVersion === ARGO ? "argo" : "flux", target, resourceVersion: "41", route: { kind: "unknown", message: `The owner of ${title(target)} could not be established.` }, files: [], unsupportedReason: `KubeCove has no definition changes for ${target.kind}.` };
}

const target = (effect: DefinitionTarget["effect"], relation: DefinitionTarget["relation"], object: PlanObjectRef, rest: Partial<DefinitionTarget> = {}): DefinitionTarget => ({ effect, relation, object, ...rest });
const inCluster = (namespace: string) => `in-cluster / ${namespace}`;
const change = (basis: DefinitionDifference["basis"], object: PlanObjectRef, beforeYaml?: string, afterYaml?: string): DefinitionDifference => ({ basis, object, ...(beforeYaml && { beforeYaml }), ...(afterYaml && { afterYaml }) });
const base = (provider: DefinitionPreview["provider"], subject: string): DefinitionPreview => ({
	provider, clusterContext: "mock-dev", inputDigest: `mock-input-${subject}`, targetDigest: `mock-targets-${subject}`,
	issues: [], targets: [], targetsComplete: true, differences: [], inputs: [], partial: [], steps: [], files: [],
});

function appSetPreview(state: GitopsDefinitionMockState): DefinitionPreview {
	const before = appSetYaml(["tenant-a", "tenant-b"], 1);
	const after = appSetYaml(["tenant-b", "tenant-c"], 2);
	const preview: DefinitionPreview = { ...base("argo", "appset"), files: [{ path: "applicationset-tenant-previews.yaml", content: after }] };
	const own = target("changed", "definition", appSet, { uid: "mock-uid-tenant-previews" });
	if (state === "partial") {
		const message = "The git generator needs a connected Argo CD server, so the Applications it would generate are not known.";
		return {
			...preview, targets: [own], targetsComplete: false,
			generation: { evaluator: "needsServer", message },
			partial: [{ kind: "needsServer", message, object: appSet }],
			differences: [{ basis: "localRender", object: application("tenant-b"), withheldReason: "The generated Applications are not known." }],
			directBlockedReason: "The affected Applications are not all known, so this change can only be exported.",
		};
	}
	const denied = state === "policy-denied";
	return {
		...preview,
		issues: [...(denied ? [
			{ severity: "error", object: application("tenant-c"), field: "spec.destination.namespace", message: "AppProject argocd/platform does not allow the destination in-cluster / tenant-c." },
			{ severity: "error", object: application("tenant-c"), message: "AppProject argocd/platform denies ClusterRole in rbac.authorization.k8s.io." },
			{ severity: "warning", object: application("tenant-c"), message: "Namespace tenant-c does not exist, and CreateNamespace is not set." },
		] satisfies DefinitionPreview["issues"] : []), controllerPolicy],
		generation: { evaluator: "local", message: "KubeCove evaluated the static list generator." },
		targets: [
			own,
			target("added", "child", application("tenant-c"), { destination: inCluster("tenant-c"), rolloutGroup: "Step 2" }),
			target("changed", "child", application("tenant-b"), { uid: "mock-uid-tenant-b", destination: inCluster("tenant-b"), rolloutGroup: "Step 1" }),
			target("removed", "child", application("tenant-a"), { uid: "mock-uid-tenant-a", destination: inCluster("tenant-a"), reason: "Its finalizer also deletes the resources it delivered." }),
			target("preserved", "child", application("tenant-ledger"), { uid: "mock-uid-tenant-ledger", destination: inCluster("tenant-ledger"), reason: "The ApplicationSet no longer generates it, and its sync policy keeps it." }),
		],
		differences: [
			change("serverDryRun", appSet, before, after),
			change("localRender", application("tenant-c"), undefined, childYaml("tenant-c", 2)),
			change("localRender", application("tenant-b"), childYaml("tenant-b", 1), childYaml("tenant-b", 2)),
			change("observedLive", application("tenant-a"), childYaml("tenant-a", 1)),
		],
		inputs: [{ label: "Argo CD version", value: "v3.4.5" }],
		...(denied && { directBlockedReason: "Fix the validation errors first. The draft can still be exported." }),
	};
}

function sourcePreview(state: GitopsDefinitionMockState): DefinitionPreview {
	const before = repositoryYaml("main");
	const after = repositoryYaml("release");
	const partial = state === "partial";
	return {
		...base("flux", "source"),
		files: [{ path: "gitrepository-platform.yaml", content: after }],
		targets: [
			target("changed", "definition", repository, { uid: "mock-uid-flux-gitrepository-platform" }),
			target("changed", "consumer", kustomization("infrastructure"), { destination: inCluster("platform"), rolloutGroup: "Before platform" }),
			target("changed", "consumer", kustomization("platform"), { destination: inCluster("platform"), rolloutGroup: "After infrastructure" }),
			target("unchanged", "consumer", release, { destination: inCluster("platform"), reason: "It uses the chart metrics-gateway, not this source." }),
		],
		inputs: [
			{ label: "Artifact", value: "sha256:82ca371d5e6f70819a2b3c4d5e6f708192a3b4c5" },
			{ label: "Path", value: "./clusters/production" },
			{ label: "Renderer", value: "kustomize v5.8.0" },
			...(partial ? [{ label: "Substitutions", value: "cluster_name, region" }] : []),
		],
		differences: [
			change("serverDryRun", repository, before, after),
			{ basis: "localRender", object: kustomization("platform"), withheldReason: partial ? "Not every input could be read, so no exact patch is shown." : "The new revision is not fetched yet. Flux reports its artifact after the source reconciles." },
		],
		partial: partial ? [
			{ kind: "missingDecryption", object: kustomization("platform"), message: "Kustomization flux-system/platform decrypts files with SOPS. KubeCove has no decryption key." },
			{ kind: "inaccessibleValues", object: release, message: "Values from Secret flux-system/gateway-values cannot be read." },
			{ kind: "missingSubstitution", object: kustomization("platform"), message: "The substitution region has no value." },
			{ kind: "undeclaredChartInput", object: release, message: "The chart metrics-gateway has no version, so its content is not pinned." },
			{ kind: "unsupportedPlugin", object: kustomization("infrastructure"), message: "Kustomization flux-system/infrastructure uses a generator plugin that KubeCove does not run." },
		] : [],
		steps: [
			"Change GitRepository flux-system/platform.",
			"Reconcile the source and wait for the artifact of branch release.",
			"Reconcile Kustomization flux-system/infrastructure, then flux-system/platform. Stop if the artifact changes.",
		],
	};
}

/** A new source with its first consumer, from the template. */
function newSourcePreview(): DefinitionPreview {
	const own = kustomization("platform");
	return {
		...base("flux", "new-source"),
		files: [{ path: "gitrepository-platform.yaml", content: repositoryYaml("main") }, { path: "kustomization-platform.yaml", content: kustomizationYaml }],
		targets: [target("added", "definition", repository), target("added", "definition", own, { destination: inCluster("platform") })],
		differences: [change("serverDryRun", repository, undefined, repositoryYaml("main")), change("serverDryRun", own, undefined, kustomizationYaml)],
		steps: ["Create GitRepository flux-system/platform.", "Create Kustomization flux-system/platform. It waits for the first artifact of the source."],
	};
}

type Mode = "cascade" | "orphan";
function appSetRetirement(mode: Mode): DefinitionPreview {
	const children = [application("tenant-a"), application("tenant-b")];
	return {
		...base("argo", `appset-${mode}`),
		targets: [
			target("removed", "definition", appSet, { uid: "mock-uid-tenant-previews" }),
			...children.map((child) => target(mode === "cascade" ? "removed" : "preserved", "child", child, { destination: inCluster(child.name) })),
		],
		retirement: {
			mode, finalizers: ["resources-finalizer.argocd.argoproj.io on 2 Applications"],
			outcomes: [
				{ mode: "cascade", effect: "Deletes the ApplicationSet, its Applications and the resources they delivered.", removed: [appSet, ...children], retained: [], complete: true },
				{ mode: "orphan", effect: "Deletes the ApplicationSet and keeps its Applications and their resources.", removed: [appSet], retained: children, complete: true },
			],
			facts: [{ label: "Applications policy in the definition", value: "sync" }, { label: "Preserve resources on deletion", value: "No" }],
		},
	};
}
function kustomizationRetirement(mode: Mode): DefinitionPreview {
	const own = kustomization("platform");
	const delivered = [ref("apps/v1", "Deployment", "platform", "metrics-gateway"), ref("v1", "Service", "platform", "metrics-gateway")];
	const reason = "Keeping what it applied needs a separate change first. Set spec.deletionPolicy to Orphan and wait until Flux observed it.";
	return {
		...base("flux", `kustomization-${mode}`),
		targets: [
			target("removed", "definition", own, { uid: "mock-uid-flux-kustomization-platform" }),
			...delivered.map((object) => target(mode === "cascade" ? "removed" : "preserved", "delivered", object)),
			target("unchanged", "consumer", repository, { reason: "Kustomization flux-system/infrastructure still uses this source." }),
		],
		retirement: {
			mode, finalizers: ["finalizers.fluxcd.io"],
			outcomes: [
				{ mode: "cascade", effect: "Deletes the Kustomization, and Flux prunes what it applied.", removed: [own, ...delivered], retained: [], complete: true },
				{ mode: "orphan", effect: "Deletes the Kustomization after its deletion policy is Orphan. What it applied keeps running.", removed: [own], retained: delivered, complete: true },
			],
			facts: [{ label: "Prune", value: "On" }, { label: "Deletion policy", value: "MirrorPrune" }, { label: "Source used by", value: "Kustomization flux-system/infrastructure" }],
		},
		steps: mode === "orphan" ? ["Set spec.deletionPolicy to Orphan.", "Wait until Flux observed it.", "Delete the Kustomization."] : [],
		...(mode === "orphan" && { directBlockedReason: reason }),
	};
}

/** Names the answer to a request: `change:<Kind>` with the kind of every file, joined by `+`, or `retire:<Kind>:<mode>`. */
export const GITOPS_DEFINITION_SUBJECTS = ["change:ApplicationSet", "change:GitRepository", "change:GitRepository+Kustomization", "retire:ApplicationSet:cascade", "retire:ApplicationSet:orphan", "retire:Kustomization:cascade", "retire:Kustomization:orphan"] as const;
type Subject = (typeof GITOPS_DEFINITION_SUBJECTS)[number];

function subjectOf(intent: DefinitionIntent): Subject {
	const name = intent.action === "retire"
		? `retire:${intent.target.kind}:${intent.mode}`
		: `change:${intent.files.map((file) => /^kind: (\w+)$/m.exec(file.content)?.[1]).join("+")}`;
	const subject = GITOPS_DEFINITION_SUBJECTS.find((candidate) => candidate === name);
	if (!subject) throw validation(`The browser mocks have no definition preview for ${name}.`);
	return subject;
}

export function gitopsDefinitionPreviewMock(subject: Subject, state: GitopsDefinitionMockState): DefinitionPreview {
	switch (subject) {
		case "change:ApplicationSet": return appSetPreview(state);
		case "change:GitRepository": return sourcePreview(state);
		case "change:GitRepository+Kustomization": return newSourcePreview();
		case "retire:ApplicationSet:cascade": return appSetRetirement("cascade");
		case "retire:ApplicationSet:orphan": return appSetRetirement("orphan");
		case "retire:Kustomization:cascade": return kustomizationRetirement("cascade");
		case "retire:Kustomization:orphan": return kustomizationRetirement("orphan");
	}
}

const targetSetChanged = validation("The affected objects changed since the preview. Preview the change again.");
export const gitopsDefinitionStartChanged = validation("Nothing was written. The affected objects changed since the review. Review the change again.");

function reviewNotices({ retirement, targets }: DefinitionPreview): string[] {
	if (retirement) {
		const outcome = retirement.outcomes.find(({ mode }) => mode === retirement.mode);
		if (!outcome) throw validation("The selected retirement outcome is missing.");
		return [
			`${retirement.mode === "cascade" ? "Cascade" : "Orphan"}: ${outcome.effect}`,
			...outcome.removed.map((object) => `Removed: ${title(object)}`),
			...outcome.retained.map((object) => `Kept: ${title(object)}`),
			...retirement.facts.map(({ label, value }) => `${label}: ${value}`),
		];
	}
	return [
		...targets.filter(({ relation }) => relation === "child").map(({ effect, object, reason }) =>
			`${effect.charAt(0).toUpperCase()}${effect.slice(1)}: ${title(object)}${reason ? ` · ${reason}` : ""}`),
		"Kubernetes stores the definition. The controller acts on it afterwards, and this does not wait for it.",
	];
}

export function gitopsDefinitionReviewMock(subject: Subject, state: GitopsDefinitionMockState): DefinitionReview {
	const definition = gitopsDefinitionPreviewMock(subject, state);
	if (definition.directBlockedReason) throw validation(definition.directBlockedReason);
	const retire = subject.startsWith("retire:");
	const item = (id: string, object: PlanObjectRef, operation: PlanItem["operation"], effect: string): PlanItem => ({
		id, operation, target: object, review: "ready", effect, uid: `mock-uid-${object.name}`, resourceVersion: "41", notices: [],
	});
	const items = definition.targets.filter((entry) => entry.relation === "definition").map(({ effect, object }, index) => {
		const id = String(index + 1);
		if (retire) return item(id, object, "delete", `Delete ${title(object)}.`);
		return effect === "added" ? item(id, object, "create", `Create ${title(object)}.`) : item(id, object, "edit", `Change ${title(object)}.`);
	});
	return {
		definition,
		plan: {
			reviewId: "mock-definition-review", kind: "gitOpsDefinition", clusterContext: definition.clusterContext, inputDigest: definition.inputDigest,
			onFailure: "stop", items, notices: reviewNotices(definition),
		},
	};
}

/** The finished run of a review in this state. */
export function gitopsDefinitionRunMock({ plan }: DefinitionReview, state: GitopsDefinitionMockState): PlanRun {
	const stopsAt = state === "lost-answer" ? 0 : state === "partial-failure" ? plan.items.length - 1 : plan.items.length;
	const items = plan.items.map(({ id, operation, target: object }, index): PlanItemOutcome => {
		const outcome = { id, operation, target: object, changedAt: now };
		if (index < stopsAt) return { ...outcome, state: "applied" };
		if (index > stopsAt) return { ...outcome, state: "notStarted" };
		return state === "lost-answer"
			? { ...outcome, state: "unconfirmed", message: "The answer from Kubernetes was lost. KubeCove does not send it again." }
			: { ...outcome, state: "failed", message: "Kubernetes refused it. Nothing was written to this object." };
	});
	return {
		runId: "mock-definition-run", kind: "gitOpsDefinition", clusterContext: plan.clusterContext, inputDigest: plan.inputDigest,
		state: stopsAt < plan.items.length ? "partial" : "completed", items, startedAt: now, finishedAt: now,
	};
}

let state: GitopsDefinitionMockState = "base";
/** Other scenarios keep details without a UID for these objects. */
let scripted = false;
let writes = 0;
let reviews = 0;
let pending: DefinitionReview | null = null;
let run: PlanRun | null = null;

export function configureGitopsDefinitions(next: GitopsDefinitionMockState): void {
	state = next;
	scripted = true;
	writes = 0;
	pending = null;
	run = null;
}

/** The UID a details read reports for a definition. A draft starts from the exact object. */
export function withDefinitionIdentity(row: ResourceSummary): ResourceSummary {
	if (!scripted || row.uid || !DEFINITIONS.some(({ apiVersion, kind, namespace, name }) => apiVersion === row.apiVersion && kind === row.kind && namespace === row.namespace && name === row.name)) return row;
	return { ...row, uid: row.apiVersion === ARGO ? `mock-uid-${row.name}` : `mock-uid-flux-${row.kind.toLowerCase()}-${row.name}` };
}

/** Definition writes that reached Kubernetes since the last setup. */
export const gitopsDefinitionWrites = () => writes;

function review({ definition, targetDigest }: DefinitionReviewRequest): DefinitionReview {
	pending = null;
	const subject = subjectOf(definition.intent);
	if (state === "changed-before-review" || targetDigest !== gitopsDefinitionPreviewMock(subject, state).targetDigest) throw targetSetChanged;
	const answer = gitopsDefinitionReviewMock(subject, state);
	pending = { ...answer, plan: { ...answer.plan, reviewId: `mock-definition-review-${++reviews}` } };
	return pending;
}

/** The Plan mock starts a definition review through this. `undefined` when the review is not one of these. */
export function startGitopsDefinitionPlan(reviewId: string | undefined): PlanRun | undefined {
	if (!pending || pending.plan.reviewId !== reviewId) return undefined;
	const reviewed = pending;
	pending = null;
	if (state === "changed-after-review") throw gitopsDefinitionStartChanged;
	run = gitopsDefinitionRunMock(reviewed, state);
	writes += run.items.filter((item) => item.state === "applied" || item.state === "unconfirmed").length;
	return run;
}

/** The last definition run, for the Plan mock's reads. */
export const gitopsDefinitionRun = () => run;

/**
 * The shared Plan commands with the definition runs in them. A review or a run that is not one of
 * these goes to the Plan mock.
 */
export function withDefinitionPlans(plans: Partial<Record<string, MockHandler>>) {
	const other = (command: string, args: MockArgs) => {
		const handler = plans[command];
		if (!handler) throw { kind: "notFound", message: "This session has no such Plan." };
		return handler(args);
	};
	const own = ({ request }: MockArgs) => {
		// SAFETY: only the typed Plan run wrappers invoke these commands.
		const { runId } = (request ?? {}) as { runId?: string };
		return run?.runId === runId ? run : undefined;
	};
	return {
		start_plan: (args: MockArgs) => {
			// SAFETY: only the typed Plan start wrapper invokes this command.
			const { confirmation } = args as { confirmation?: { reviewId?: string } };
			return startGitopsDefinitionPlan(confirmation?.reviewId) ?? other("start_plan", args);
		},
		get_plan_run: (args: MockArgs) => own(args) ?? other("get_plan_run", args),
		stop_plan_run: (args: MockArgs) => own(args) ?? other("stop_plan_run", args),
		list_plan_runs: async (args: MockArgs) => {
			const others = plans.list_plan_runs ? await plans.list_plan_runs(args) : [];
			return [...(run ? [run] : []), ...(Array.isArray(others) ? others : [])];
		},
	};
}

interface DefinitionArgs {
	request?: object;
}

export const gitopsDefinitionsHandlers = {
	list_gitops_definition_templates: () => gitopsDefinitionTemplates,
	// SAFETY: only the typed definition wrappers invoke these commands.
	get_gitops_definition: (args: DefinitionArgs) => gitopsDefinitionStateMock((args.request as DefinitionStateRequest).target),
	// SAFETY: the typed preview wrapper sends a complete request.
	preview_gitops_definition: (args: DefinitionArgs) => gitopsDefinitionPreviewMock(subjectOf((args.request as DefinitionRequest).intent), state),
	// SAFETY: the typed review wrapper sends a complete request.
	review_gitops_definition: (args: DefinitionArgs) => review(args.request as DefinitionReviewRequest),
};
