import type { StatusTone } from "@/components/status-badge-styles";
import type { DeliveryObjectRef } from "@/lib/delivery-types";
import type { ArgoAdminDestination, ArgoAdminInstance, ArgoAdminProject, ArgoAdminRepository, ArgoNotifications, ArgoProjectRole, ArgoSignIn, GitOpsConfigurationState, GitOpsConnectionHealth, GitOpsDependents } from "@/lib/gitops-admin-types";
import type { GitOpsReadGap } from "@/lib/gitops-controllers";

// `rust/gpui/src/gitops_admin/` renders the same names and parts.

export interface AdminPart {
	text: string;
	/** Shown as a badge. */
	tone?: StatusTone;
	/** A reported failure, shown as text of its own. */
	alert?: boolean;
}

export interface AdminRow {
	/** Stable between reads, so a refresh never moves the keyboard focus to another object's button. */
	key: string;
	name: string;
	parts: AdminPart[];
	/** Lines below the row that are not part of its accessible name. */
	notes: string[];
	/** The object that registers or defines the row. */
	object?: DeliveryObjectRef;
}

export interface AdminSection {
	name: string;
	rows: AdminRow[];
}

type RowDraft = Omit<AdminRow, "key" | "notes"> & { notes?: (string | undefined)[] };

const MAX_NOTES = 5;

export const plain = (text: string): AdminPart => ({ text });
export const objectName = ({ kind, namespace, name }: Pick<DeliveryObjectRef, "kind" | "namespace" | "name">) => `${kind} ${namespace ? `${namespace}/` : ""}${name}`;
export const counted = (count: number, noun: string) => `${count} ${noun}${count === 1 ? "" : "s"}`;
export const rowLabel = ({ name, parts }: AdminRow) => [name, ...parts.map(({ text }) => text)].join(" · ");
export const usedBy = ({ objects, hidden }: GitOpsDependents) => plain(`Used by ${hidden ? "at least " : ""}${objects.length}`);

/** At most five lines, and how many are left out. */
export function listed(lines: string[], noun: string): string[] {
	return lines.length <= MAX_NOTES ? lines : [...lines.slice(0, MAX_NOTES), `${counted(lines.length - MAX_NOTES, `more ${noun}`)}`];
}

const urgency = ({ parts }: RowDraft) => (parts.some(({ tone, alert }) => alert || tone === "error") ? 0 : parts.some(({ tone }) => tone === "warning") ? 1 : 2);

/** Failing rows first, then warnings, otherwise in the order of the read. */
export function section(name: string, drafts: RowDraft[]): AdminSection {
	const seen = new Map<string, number>();
	const rows = drafts.toSorted((a, b) => urgency(a) - urgency(b)).map((draft) => {
		const identity = `${draft.object?.uid ?? ""} ${draft.name}`;
		const nth = seen.get(identity) ?? 0;
		seen.set(identity, nth + 1);
		return { ...draft, key: `${identity} ${nth}`, notes: (draft.notes ?? []).filter((note) => note !== undefined) };
	});
	return { name, rows };
}

export function gapLines(gaps: GitOpsReadGap[]): string[] {
	return gaps.map(({ outcome, permission, namespace }) => `${outcome === "denied" ? "Denied" : "Failed"}: ${permission} in ${namespace ?? "all namespaces"}`);
}

const CONNECTIONS = {
	working: { text: "Working" },
	failing: { text: "Failing", tone: "error" },
	notReported: { text: "Not reported" },
} satisfies Record<GitOpsConnectionHealth["state"], AdminPart>;

const managedBy = (owner: DeliveryObjectRef | undefined): AdminPart[] => (owner ? [plain(`Managed by ${owner.kind} ${owner.name}`)] : []);
const failingDetail = ({ state, detail }: GitOpsConnectionHealth) => (state === "failing" ? detail : undefined);

function repositoryRow(repository: ArgoAdminRepository): RowDraft {
	const { object, name, url, repositoryType, connection, role, dependents } = repository;
	return {
		name: name || url,
		object,
		parts: [
			...(name && name !== url ? [plain(url)] : []),
			plain(repositoryType),
			CONNECTIONS[connection.state],
			...managedBy(repository.managedBy),
			...(role === "unregistered" ? [{ text: "Not registered", tone: "warning" } as const] : []),
			...(role === "credentialTemplate" ? [plain("Credential template")] : []),
			usedBy(dependents),
		],
		notes: [failingDetail(connection), dependents.hidden?.message],
	};
}

function destinationRow(destination: ArgoAdminDestination): RowDraft {
	const { object, name, server, registered, connection, dependents } = destination;
	return {
		name,
		object,
		parts: [
			...(server && server !== name ? [plain(server)] : []),
			...(registered ? [] : [{ text: "Not registered", tone: "warning" } as const]),
			CONNECTIONS[connection.state],
			...managedBy(destination.managedBy),
			usedBy(dependents),
		],
		notes: [failingDetail(connection), dependents.hidden?.message],
	};
}

/** `p, proj:shop:deployer, applications, sync, shop/*, allow` reads `sync applications shop/*`. */
function policyText(policy: string): string {
	const [, , resource, action, object, effect] = policy.split(",").map((field) => field.trim());
	if (!resource || !action) return policy;
	return `${effect === "deny" ? "not " : ""}${action} ${resource}${object ? ` ${object}` : ""}`;
}

function roleText({ name, policies, groups, tokens }: ArgoProjectRole): string {
	return [
		`Role ${name}: ${policies.map(policyText).join(", ") || "no policy"}`,
		...(groups.length ? [`groups ${groups.join(", ")}`] : []),
		...(tokens ? [counted(tokens, "token")] : []),
	].join(" · ");
}

function projectRow({ object, description, roles, orphans, dependents }: ArgoAdminProject): RowDraft {
	return {
		name: object.name,
		object,
		parts: [plain(counted(roles.length, "role")), plain(`Orphan monitoring ${orphans.enabled ? "on" : "off"}`), usedBy(dependents)],
		notes: [
			description || undefined,
			...listed(roles.map(roleText), "role"),
			orphans.reporting ? `${counted(orphans.reporting, "Application")} with orphaned resources` : undefined,
			dependents.hidden?.message,
		],
	};
}

/** Unreadable is never shown as not configured. */
function configuration(state: GitOpsConfigurationState, types: string[]): AdminPart[] {
	if (state === "notConfigured") return [plain("Not configured")];
	if (state === "unreadable") return [{ text: "Not readable", tone: "warning" }];
	return types.map(plain);
}

function signInRow({ state, types, adminEnabled, defaultRole }: ArgoSignIn): RowDraft {
	return {
		name: "Sign-in",
		parts: [
			...configuration(state, types),
			...(adminEnabled === undefined ? [] : [plain(`Admin account ${adminEnabled ? "on" : "off"}`)]),
			...(defaultRole ? [plain(`Default role ${defaultRole}`)] : []),
		],
	};
}

function notificationsRow({ state, services, triggers, templates }: ArgoNotifications): RowDraft {
	return {
		name: "Notifications",
		parts: [
			...configuration(state, services),
			...(state === "configured" ? [plain(counted(triggers.length, "trigger")), plain(counted(templates, "template"))] : []),
		],
	};
}

export const ARGO_SECTIONS = { repositories: "Repositories", destinations: "Destinations", projects: "Projects", configuration: "Configuration" } as const;

export function argoSections(instance: ArgoAdminInstance): AdminSection[] {
	return [
		section(ARGO_SECTIONS.repositories, instance.repositories.map(repositoryRow)),
		section(ARGO_SECTIONS.destinations, instance.destinations.map(destinationRow)),
		section(ARGO_SECTIONS.projects, instance.projects.map(projectRow)),
		section(ARGO_SECTIONS.configuration, [
			...(instance.signIn ? [signInRow(instance.signIn)] : []),
			...(instance.notifications ? [notificationsRow(instance.notifications)] : []),
		]),
	];
}
