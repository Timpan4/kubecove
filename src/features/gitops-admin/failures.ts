import type { DeliveryObjectRef } from "@/lib/delivery-types";
import type { GitOpsAffectedConsumer, GitOpsFailureGroup, GitOpsIndependentFailure, GitOpsSharedFailures } from "@/lib/gitops-admin-types";
import type { GitOpsControllerProvider } from "@/lib/gitops-controllers";
import { objectName } from "./admin-rows";

export const PROVIDERS = { argo: "Argo CD", flux: "Flux" } satisfies Record<GitOpsControllerProvider, string>;

export interface FailureRow {
	object: DeliveryObjectRef;
	name: string;
	/** Waiting objects have not failed. */
	state?: "Failing" | "Waiting";
	details: string[];
}

export interface ProviderFailures {
	provider: GitOpsControllerProvider;
	groups: GitOpsFailureGroup[];
	independent: GitOpsIndependentFailure[];
}

/** Only providers with something to show. */
export function providerFailures({ groups, independent }: GitOpsSharedFailures): ProviderFailures[] {
	return (["argo", "flux"] as const)
		.map((provider) => ({
			provider,
			groups: groups.filter(({ cause }) => cause.provider === provider),
			independent: independent.filter((failure) => failure.provider === provider),
		}))
		.filter((failures) => failures.groups.length > 0 || failures.independent.length > 0);
}

export function consumerRow({ object, state, message, via }: GitOpsAffectedConsumer): FailureRow {
	return {
		object,
		name: objectName(object),
		state: state === "failing" ? "Failing" : "Waiting",
		details: [...(message ? [message] : []), ...(via ? [`Waits for ${objectName(via)}`] : [])],
	};
}

export const independentRow = ({ object, message }: GitOpsIndependentFailure): FailureRow => ({ object, name: objectName(object), details: [message] });

export const failureLabel = ({ name, state, details }: FailureRow) => [`Open ${name}`, ...(state ? [state] : []), ...details].join(" · ");
