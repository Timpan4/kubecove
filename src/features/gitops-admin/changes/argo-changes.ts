import type { DeliveryObjectRef } from "@/lib/delivery-types";
import type { ArgoAdminInstance, ArgoAdminProject, ArgoProjectDestination, ArgoProjectSettings, ArgoRepositoryType, GitOpsAdminChange, GitOpsAdminTarget, GitOpsCredentialReference } from "@/lib/gitops-admin-types";
import type { ResourceSummary } from "@/lib/types";
import { ARGO_SECTIONS } from "../admin-rows";

// Every change starts here. The backend reads the credential itself: a form only names a Secret.

export type ArgoChangeKind = "registerRepository" | "registerDestination" | "createProject" | "rotateCredential" | "editProject";

export type ChangeSection = typeof ARGO_SECTIONS.repositories | typeof ARGO_SECTIONS.destinations | typeof ARGO_SECTIONS.projects;

export interface ChangeForm {
	kind: ArgoChangeKind;
	section: ChangeSection;
	/** Names the form and the button that opened it. */
	title: string;
	target?: GitOpsAdminTarget;
	/** The live project that an edit starts from. */
	project?: ArgoAdminProject;
	/** The controller that owns the object and can overwrite the change. */
	managedBy?: DeliveryObjectRef;
}

export type OrphanChoice = "off" | "on" | "warn";

export interface ChangeInput {
	name: string;
	url: string;
	repositoryType: ArgoRepositoryType;
	server: string;
	/** The UID of the chosen Secret, `NO_CREDENTIAL`, or empty while nothing is chosen. */
	credential: string;
	description: string;
	sourceRepos: string;
	destinations: string;
	orphans: OrphanChoice;
}

export type CredentialSecret = Pick<GitOpsCredentialReference, "name" | "uid">;

export const NO_CREDENTIAL = "none";

const SECTION_FORMS = {
	[ARGO_SECTIONS.repositories]: { kind: "registerRepository", title: "Register repository" },
	[ARGO_SECTIONS.destinations]: { kind: "registerDestination", title: "Register destination" },
	[ARGO_SECTIONS.projects]: { kind: "createProject", title: "Create project" },
} satisfies Record<ChangeSection, Pick<ChangeForm, "kind" | "title">>;

export const isChangeSection = (name: string): name is ChangeSection => name in SECTION_FORMS;
export const sectionForm = (section: ChangeSection): ChangeForm => ({ section, ...SECTION_FORMS[section] });

export interface RowChange {
	label: string;
	/** Opens a form. */
	form?: ChangeForm;
	/** Goes straight to the review. */
	change?: GitOpsAdminChange;
}

const REMOVALS = { [ARGO_SECTIONS.repositories]: "removeRepository", [ARGO_SECTIONS.destinations]: "removeDestination", [ARGO_SECTIONS.projects]: "removeProject" } as const;

/** Nothing for a row without an object that is known by its UID. */
export function rowChanges(instance: ArgoAdminInstance, section: ChangeSection, rowName: string, object: DeliveryObjectRef | undefined): RowChange[] {
	if (!object?.uid) return [];
	const { uid, name } = object;
	const target = { name, uid };
	const removal: RowChange = { label: `Remove ${rowName}`, change: { action: REMOVALS[section], target } };
	if (section === ARGO_SECTIONS.projects) {
		const project = instance.projects.find((item) => item.object.uid === uid);
		const title = `Edit ${rowName}`;
		return project ? [{ label: title, form: { kind: "editProject", section, title, target, project } }, removal] : [removal];
	}
	const managedBy = [...instance.repositories, ...instance.destinations].find((item) => item.object?.uid === uid)?.managedBy;
	const title = `Rotate credential ${rowName}`;
	return [{ label: title, form: { kind: "rotateCredential", section, title, target, ...(managedBy && { managedBy }) } }, removal];
}

const destinationLine = ({ server, name, namespace }: ArgoProjectDestination) => `${server || name || ""} ${namespace}`;

export function initialInput({ kind, project }: ChangeForm): ChangeInput {
	return {
		name: "",
		url: "",
		repositoryType: "git",
		server: "",
		credential: kind === "registerRepository" ? NO_CREDENTIAL : "",
		description: project?.description ?? "",
		sourceRepos: project?.sourceRepos.join("\n") ?? "",
		destinations: project?.destinations.map(destinationLine).join("\n") ?? "",
		orphans: project?.orphans.enabled ? (project.orphans.warns ? "warn" : "on") : "off",
	};
}

/** The Secrets a form offers. The object being changed is never its own credential. */
export function credentialSecrets(resources: ResourceSummary[], namespace: string, target?: GitOpsAdminTarget): CredentialSecret[] {
	return resources
		.flatMap((resource) => (resource.kind === "Secret" && resource.namespace === namespace && resource.uid && resource.uid !== target?.uid ? [{ name: resource.name, uid: resource.uid }] : []))
		.toSorted((a, b) => a.name.localeCompare(b.name));
}

export type ChangeResult = { change: GitOpsAdminChange } | { error: string };

const lines = (text: string) => text.split("\n").map((line) => line.trim()).filter(Boolean);

/** A credential in the URL would be shown and stored like any other text. `ssh://git@host` holds none. */
function hasUrlCredential(url: string): boolean {
	const [, scheme = "", authority = ""] = /^([a-z][a-z0-9+.-]*):\/\/([^/?#]*)/i.exec(url) ?? [];
	const user = authority.includes("@") ? authority.slice(0, authority.lastIndexOf("@")) : "";
	return url.includes("?") || user.includes(":") || (user !== "" && scheme.toLowerCase() !== "ssh");
}

function projectSettings(input: ChangeInput, project: ArgoAdminProject | undefined): ArgoProjectSettings | null {
	// A live entry can name both a server and a name, so an unchanged line keeps the whole entry.
	const live = new Map(project?.destinations.map((destination) => [destinationLine(destination), destination]));
	const destinations: ArgoProjectDestination[] = [];
	for (const line of lines(input.destinations)) {
		const known = live.get(line);
		const [, cluster, namespace] = /^(.*\S)\s+(\S+)$/.exec(line) ?? [];
		if (known) destinations.push(known);
		else if (cluster && namespace) destinations.push(cluster === "*" || cluster.includes("://") ? { server: cluster, namespace } : { name: cluster, namespace });
		else return null;
	}
	const description = input.description.trim();
	return {
		...(description && { description }),
		sourceRepos: lines(input.sourceRepos),
		destinations,
		...(input.orphans !== "off" && { orphanWarnings: input.orphans === "warn" }),
	};
}

/** What the form asks the backend to review, or why it cannot be asked yet. */
export function buildChange(form: ChangeForm, input: ChangeInput, secrets: CredentialSecret[]): ChangeResult {
	const name = input.name.trim();
	const chosen = secrets.find(({ uid }) => uid === input.credential);
	const credential: GitOpsCredentialReference | undefined = chosen && { source: "secret", ...chosen };
	const noCredential = { error: "Choose the Secret that holds the credential." };
	const noDestination = { error: "Write each destination as a cluster and a namespace." };
	if (!form.target && !name) return { error: "Enter a name." };
	switch (form.kind) {
		case "registerRepository":
		case "registerDestination": {
			const isRepository = form.kind === "registerRepository";
			const url = (isRepository ? input.url : input.server).trim();
			if (!url) return { error: "Enter a URL." };
			if (hasUrlCredential(url)) return { error: "Remove the user name, password and query from the URL. Pick a credential Secret instead." };
			if (!isRepository) return credential ? { change: { action: "registerDestination", name, server: url, credential } } : noCredential;
			// A Secret that has left the list is not the same as wanting none.
			if (!credential && input.credential !== NO_CREDENTIAL) return noCredential;
			return { change: { action: "registerRepository", name, url, repositoryType: input.repositoryType, ...(credential && { credential }) } };
		}
		case "rotateCredential": {
			if (!credential || !form.target) return noCredential;
			const action = form.section === ARGO_SECTIONS.destinations ? "rotateDestinationCredential" : "rotateRepositoryCredential";
			return { change: { action, target: form.target, credential } };
		}
		case "createProject": {
			const settings = projectSettings(input, undefined);
			return settings ? { change: { action: "createProject", name, settings } } : noDestination;
		}
		case "editProject": {
			const settings = projectSettings(input, form.project);
			if (!form.target || !form.project) return { error: "Read the inventory again." };
			return settings ? { change: { action: "editProject", target: form.target, resourceVersion: form.project.resourceVersion, settings } } : noDestination;
		}
	}
}
