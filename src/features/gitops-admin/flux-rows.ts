import type { FluxAdminController, FluxAdminInventory, FluxCrossNamespaceReference, FluxImpersonation, FluxInstanceSummary, FluxReconciliationLatency, FluxResourceSetSummary, FluxSourceFailure, FluxTenantBoundary, FluxTenantIdentity } from "@/lib/gitops-admin-types";
import { type AdminPart, type AdminSection, counted, listed, objectName, plain, section, usedBy } from "./admin-rows";

type RowDraft = Parameters<typeof section>[1][number];

function controllerRow({ component, version, crossNamespaceRefsBlocked, defaultServiceAccount }: FluxAdminController): RowDraft {
	const references = crossNamespaceRefsBlocked === undefined ? "not known" : crossNamespaceRefsBlocked ? "blocked" : "allowed";
	return {
		name: component,
		parts: [
			plain(version ?? "Version unknown"),
			plain(`Cross-namespace references ${references}`),
			...(defaultServiceAccount ? [plain(`Default service account ${defaultServiceAccount}`)] : []),
		],
	};
}

function latencyRow({ object, interval, duration, overdue, lastReconciledAt }: FluxReconciliationLatency, time: (value: string) => string): RowDraft {
	return {
		name: objectName(object),
		object,
		parts: [
			...(interval ? [plain(`Every ${interval}`)] : []),
			...(duration ? [plain(`Took ${duration}`)] : []),
			...(overdue ? [{ text: "Overdue", tone: "warning" } as const] : []),
		],
		notes: [lastReconciledAt ? `Last finished ${time(lastReconciledAt)}` : "No finished reconciliation reported"],
	};
}

function sourceFailureRow({ object, message, dependents }: FluxSourceFailure): RowDraft {
	return { name: objectName(object), object, parts: [{ text: message, alert: true }, usedBy(dependents)], notes: [dependents.hidden?.message] };
}

const TENANT_IDENTITY = {
	ownAccounts: plain("Own service account"),
	controller: { text: "Controller permissions", tone: "warning" },
	notKnown: { text: "Not known", tone: "warning" },
} satisfies Record<FluxTenantIdentity, AdminPart>;

function tenantRow({ namespace, objects, identity, detail }: FluxTenantBoundary): RowDraft {
	return {
		name: namespace,
		parts: [TENANT_IDENTITY[identity], plain(counted(objects, "object")), plain(detail)],
	};
}

function referenceRow({ object, target, field, blocked }: FluxCrossNamespaceReference): RowDraft {
	const state: AdminPart = blocked === undefined ? { text: "Not known", tone: "warning" } : blocked ? { text: "Blocked", tone: "error" } : plain("Allowed");
	return { name: objectName(object), object, parts: [plain(objectName(target)), plain(field), state] };
}

function serviceAccountRow({ namespace, serviceAccount, exists, defaulted, objects }: FluxImpersonation): RowDraft {
	const state: AdminPart = exists === undefined ? { text: "Not checked", tone: "warning" } : exists ? plain("Found") : { text: "Not found", tone: "error" };
	return {
		name: `${namespace}/${serviceAccount}`,
		parts: [state, ...(defaulted ? [plain("Controller default")] : []), plain(`Used by ${objects.length}`)],
	};
}

const readiness = (ready: boolean | undefined): AdminPart => (ready === undefined ? { text: "Not reported", tone: "warning" } : ready ? plain("Ready") : { text: "Not ready", tone: "error" });

function instanceRow({ object, ready, message, requestedVersion, appliedRevision, sync }: FluxInstanceSummary): RowDraft {
	const version = appliedRevision ?? requestedVersion;
	return {
		name: objectName(object),
		object,
		parts: [readiness(ready), ...(version ? [plain(version)] : [])],
		notes: [ready ? undefined : message, sync ? `Syncs from ${sync}` : undefined],
	};
}

function resourceSetRow({ object, ready, message, inputProviders, inlineInputs, generated }: FluxResourceSetSummary): RowDraft {
	return {
		name: objectName(object),
		object,
		parts: [readiness(ready), plain(counted(inputProviders.length, "input provider")), plain(counted(generated.length, "generated object"))],
		notes: [
			ready ? undefined : message,
			inlineInputs ? counted(inlineInputs, "inline input") : undefined,
			...listed(inputProviders.map((provider) => `Reads inputs from ${objectName(provider)}`), "input provider"),
			...listed(generated.map((item) => `Generates ${objectName(item)}`), "generated object"),
		],
	};
}

/** What needs attention comes first. */
export function fluxSections(inventory: FluxAdminInventory, time: (value: string) => string): AdminSection[] {
	const { controllers, latency, sourceFailures, tenants, crossNamespace, impersonation, operator } = inventory;
	return [
		section("Source failures", sourceFailures.map(sourceFailureRow)),
		section("Controllers", controllers.map(controllerRow)),
		section("Reconciliation", latency.map((item) => latencyRow(item, time))),
		section("Tenants", tenants.map(tenantRow)),
		section("Cross-namespace references", crossNamespace.map(referenceRow)),
		section("Service accounts", impersonation.map(serviceAccountRow)),
		section("Flux Operator", [...(operator?.instances.map(instanceRow) ?? []), ...(operator?.resourceSets.map(resourceSetRow) ?? [])]),
	];
}

/** Kinds that are missing, and kinds nobody could ask about, are different claims. */
export function kindLines({ missingKinds, unknownKinds }: FluxAdminInventory): string[] {
	return [
		...(missingKinds.length ? [`CRDs not served: ${missingKinds.join(", ")}`] : []),
		...(unknownKinds.length ? [`API discovery did not answer for: ${unknownKinds.join(", ")}`] : []),
	];
}
