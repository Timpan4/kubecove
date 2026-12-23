import { GITOPS_CONTROLLER_MODES } from "../../src/lib/tauri-dev-mock-gitops-controllers";
import { type StepParsers, boolean, oneOf, string, strings } from "./contract-values";

const PROVIDERS = ["Argo CD", "Flux"] as const;

export const gitOpsControllersSteps = {
	/** Switches the mock and rereads the page through its Refresh control. */
	configureGitOpsControllers: (item) => ({ mode: oneOf(GITOPS_CONTROLLER_MODES, item.mode, "a controller mode") }),
	/** Without `detail`, the panel shows only the ready count. */
	expectGitOpsControllers: (item) => ({ provider: oneOf(PROVIDERS, item.provider, "a provider"), status: string(item.status), detail: item.detail === undefined ? undefined : string(item.detail) }),
	toggleGitOpsControllers: (item) => ({ provider: oneOf(PROVIDERS, item.provider, "a provider"), expanded: boolean(item.expanded) }),
	/** `facts` are parts of the row's accessible name. */
	expectGitOpsController: (item) => ({ kind: string(item.kind), name: string(item.name), namespace: string(item.namespace), facts: strings(item.facts, false) }),
	expectNoGitOpsController: (item) => ({ kind: string(item.kind), name: string(item.name), namespace: string(item.namespace) }),
	openGitOpsController: (item) => ({ kind: string(item.kind), name: string(item.name), namespace: string(item.namespace) }),
} satisfies StepParsers;
