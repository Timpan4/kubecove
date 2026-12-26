import { isMap, isScalar, parseAllDocuments, stringify, type Document } from "yaml";
import type { DefinitionIssue } from "@/lib/gitops-definitions-types";
import { isBoolean, isRecord, isString } from "@/lib/type-guards";

// The common choices of a definition as fields. The YAML stays the one source of the draft: a field
// reads its value from the text and writes it back, so nothing that has no field is lost.

type Path = readonly string[];

interface FieldSpec {
	label: string;
	path: Path;
	/** `present` is on when the key exists, as in `syncPolicy.automated`. */
	type: "text" | "duration" | "check" | "present" | "select";
	options?: readonly string[];
	required?: boolean;
	/** Shown only while this key exists. */
	when?: Path;
}

interface FieldGroup {
	title: string;
	fields: readonly FieldSpec[];
}

export interface FormField extends Omit<FieldSpec, "when"> {
	/** The field path as the backend names it in an issue. */
	id: string;
	value: string;
	checked: boolean;
}

export type DefinitionForm =
	| { state: "ready"; kind: string; namespace: string; name: string; groups: { title: string; fields: FormField[] }[]; note?: string }
	| { state: "unavailable"; reason: string };

const text = (label: string, path: string, required = false): FieldSpec => ({ label, path: path.split("."), type: "text", required });
const duration = (label: string, path: string, required = false): FieldSpec => ({ label, path: path.split("."), type: "duration", required });
const check = (label: string, path: string, when?: string): FieldSpec => ({ label, path: path.split("."), type: "check", ...(when && { when: when.split(".") }) });
const select = (label: string, path: string, options: readonly string[]): FieldSpec => ({ label, path: path.split("."), type: "select", options });

const IDENTITY: FieldGroup = { title: "Definition", fields: [text("Name", "metadata.name", true), text("Namespace", "metadata.namespace", true)] };
const INTERVAL = duration("Interval", "spec.interval", true);
const SECRET = text("Existing Secret", "spec.secretRef.name");
const CHART_SOURCES = ["HelmRepository", "GitRepository", "Bucket"];

function argoApplication(spec: string): FieldGroup[] {
	return [
		{ title: "Source", fields: [
			text("Project", `${spec}.project`, true), text("Repository", `${spec}.source.repoURL`, true), text("Path", `${spec}.source.path`),
			text("Chart", `${spec}.source.chart`), text("Revision", `${spec}.source.targetRevision`),
		] },
		{ title: "Destination", fields: [
			text("Cluster server", `${spec}.destination.server`), text("Cluster name", `${spec}.destination.name`), text("Destination namespace", `${spec}.destination.namespace`),
		] },
		{ title: "Sync policy", fields: [
			{ label: "Sync automatically", path: `${spec}.syncPolicy.automated`.split("."), type: "present" },
			check("Prune removed resources", `${spec}.syncPolicy.automated.prune`, `${spec}.syncPolicy.automated`),
			check("Undo manual changes", `${spec}.syncPolicy.automated.selfHeal`, `${spec}.syncPolicy.automated`),
		] },
	];
}

const source = (...fields: FieldSpec[]): FieldGroup[] => [{ title: "Source", fields: [...fields, INTERVAL] }];

const GROUPS = new Map<string, readonly FieldGroup[]>([
	["Application", argoApplication("spec")],
	["ApplicationSet", argoApplication("spec.template.spec")],
	["AppProject", [{ title: "Project", fields: [text("Description", "spec.description")] }]],
	["GitRepository", source(text("Repository", "spec.url", true), text("Branch", "spec.ref.branch"), text("Tag", "spec.ref.tag"), SECRET)],
	["OCIRepository", source(text("Repository", "spec.url", true), text("Tag", "spec.ref.tag"), text("Digest", "spec.ref.digest"), SECRET)],
	["HelmRepository", source(text("Repository", "spec.url", true), SECRET)],
	["HelmChart", source(text("Chart", "spec.chart", true), text("Version", "spec.version"), select("Source kind", "spec.sourceRef.kind", CHART_SOURCES), text("Source name", "spec.sourceRef.name", true))],
	["Bucket", source(text("Endpoint", "spec.endpoint", true), text("Bucket", "spec.bucketName", true), SECRET)],
	["Kustomization", [
		{ title: "Source", fields: [select("Source kind", "spec.sourceRef.kind", ["GitRepository", "OCIRepository", "Bucket"]), text("Source name", "spec.sourceRef.name", true), text("Path", "spec.path")] },
		{ title: "Reconcile", fields: [
			INTERVAL, duration("Timeout", "spec.timeout"), text("Target namespace", "spec.targetNamespace"), text("Service account", "spec.serviceAccountName"),
			check("Prune removed resources", "spec.prune"), check("Wait until healthy", "spec.wait"),
		] },
	]],
	["HelmRelease", [
		{ title: "Chart", fields: [
			text("Chart", "spec.chart.spec.chart"), text("Version", "spec.chart.spec.version"),
			select("Source kind", "spec.chart.spec.sourceRef.kind", CHART_SOURCES), text("Source name", "spec.chart.spec.sourceRef.name"),
		] },
		{ title: "Reconcile", fields: [INTERVAL, duration("Timeout", "spec.timeout"), text("Target namespace", "spec.targetNamespace"), text("Service account", "spec.serviceAccountName")] },
	]],
	["ImageRepository", source(text("Image", "spec.image", true), SECRET)],
	["ImagePolicy", [{ title: "Policy", fields: [text("Image repository", "spec.imageRepositoryRef.name", true), text("Version range", "spec.policy.semver.range")] }]],
	["ImageUpdateAutomation", [
		{ title: "Source", fields: [text("Source name", "spec.sourceRef.name", true), INTERVAL] },
		{ title: "Update", fields: [text("Path to update", "spec.update.path"), text("Branch to read", "spec.git.checkout.ref.branch"), text("Branch to push", "spec.git.push.branch")] },
	]],
	["Alert", [{ title: "Notification", fields: [text("Provider", "spec.providerRef.name", true), select("Severity", "spec.eventSeverity", ["info", "error"])] }]],
	["Provider", [{ title: "Notification", fields: [text("Type", "spec.type", true), text("Channel", "spec.channel"), text("Existing Secret", "spec.secretRef.name")] }]],
	["Receiver", [{ title: "Webhook", fields: [text("Type", "spec.type", true), text("Existing Secret", "spec.secretRef.name", true)] }]],
]);

type Parsed = { document: Document.Parsed; error: null } | { document: null; error: string };

function parseOne(content: string): Parsed {
	const documents = parseAllDocuments(content, { prettyErrors: true, uniqueKeys: true });
	if (!Array.isArray(documents)) return { document: null, error: "This file is empty." };
	const failed = documents.find(({ errors }) => errors.length > 0)?.errors[0];
	if (failed) {
		const line = failed.linePos?.[0].line;
		return { document: null, error: `The YAML is not valid${line ? ` at line ${line}` : ""}. Fix it to use the fields.` };
	}
	const [document, second] = documents;
	if (second) return { document: null, error: "This file has several documents. Change them in the YAML." };
	return document && isMap(document.contents) ? { document, error: null } : { document: null, error: "This file has no definition." };
}

const stringAt = (document: Document.Parsed, path: Path): string => {
	const value: unknown = document.getIn(path);
	return isString(value) || isBoolean(value) || Number.isFinite(value) ? String(value) : "";
};

export function readForm(content: string): DefinitionForm {
	const { document, error } = parseOne(content);
	if (!document) return { state: "unavailable", reason: error };
	const kind = stringAt(document, ["kind"]);
	const groups = GROUPS.get(kind);
	if (!groups) return { state: "unavailable", reason: `There are no fields for ${kind || "this file"}. Change it in the YAML.` };
	const chartRef = kind === "HelmRelease" && document.hasIn(["spec", "chartRef"]);
	const severalSources = ["spec.sources", "spec.template.spec.sources"].some((path) => document.hasIn(path.split(".")));
	return {
		state: "ready",
		kind,
		namespace: stringAt(document, ["metadata", "namespace"]),
		name: stringAt(document, ["metadata", "name"]),
		groups: [IDENTITY, ...groups.filter(({ title }) => !(chartRef && title === "Chart"))].map(({ title, fields }) => ({
			title,
			fields: fields
				.filter(({ path, when }) => (!when || document.hasIn(when)) && !(severalSources && path.includes("source")))
				.map(({ when: _when, ...field }) => ({
					...field,
					id: field.path.join("."),
					value: stringAt(document, field.path),
					// `enabled: false` turns off a key that is there.
					checked: field.type === "present" ? document.hasIn(field.path) && document.getIn([...field.path, "enabled"]) !== false : document.getIn(field.path) === true,
				})),
		})),
		...(chartRef && { note: "This HelmRelease uses spec.chartRef. Change its chart in the YAML." }),
		...(severalSources && { note: "This definition has several sources. Change them in the YAML." }),
	};
}

/** Writes one field into the text. An empty text field removes its key. */
export function writeField(content: string, { path, type }: Pick<FieldSpec, "path" | "type">, value: string | boolean): string {
	const { document } = parseOne(content);
	if (!document) return content;
	const removes = value === "" || (type === "present" && value === false);
	if (!removes && type !== "present") {
		// Only the value changes, so comments, quotes and layout elsewhere stay as the user wrote them.
		const node: unknown = document.getIn(path, true);
		if (isScalar(node) && node.range && !node.anchor && !node.tag && !String(node.type).startsWith("BLOCK")) {
			const [start, end] = node.range;
			if (end > start) return content.slice(0, start) + stringify(value, { lineWidth: 0 }).trimEnd() + content.slice(end);
		}
	}
	if (removes) {
		if (!document.hasIn(path)) return content;
		document.deleteIn(path);
		// An empty reference, such as `secretRef: {}`, is not valid. `spec` itself stays.
		for (let depth = path.length - 1; depth > 1; depth -= 1) {
			const parent: unknown = document.getIn(path.slice(0, depth));
			if (!isMap(parent) || parent.items.length > 0) break;
			document.deleteIn(path.slice(0, depth));
		}
	} else if (type !== "present") document.setIn(path, value);
	else if (document.hasIn(path)) document.deleteIn([...path, "enabled"]);
	else document.setIn(path, document.createNode({}));
	return document.toString({ lineWidth: 0 });
}

const DURATION = /^(?:\d+(?:\.\d+)?(?:ms|s|m|h))+$/;

/** What can be said about a value without a cluster. The backend checks everything again. */
export function localFieldError({ type, required, value }: Pick<FormField, "type" | "required" | "value">): string | null {
	if (!value.trim()) return required ? "Enter a value." : null;
	if (type === "duration" && !DURATION.test(value) && !value.includes("<")) return "Use a duration such as 10m or 1h30m.";
	return null;
}

/** An Application of an ApplicationSet comes from its template, so its issues belong to the template's fields. */
function draftField(form: Extract<DefinitionForm, { state: "ready" }>, { object, field }: DefinitionIssue): string | null {
	if (!field || !object) return field ?? null;
	if (object.kind === form.kind && object.name === form.name && (object.namespace ?? "") === form.namespace) return field;
	return form.kind === "ApplicationSet" && object.kind === "Application" && field.startsWith("spec.") ? `spec.template.${field}` : null;
}

/**
 * The issues of a preview by field ID. `previewed` is the text they are about: a field that changed
 * since then has no issue until the next preview.
 */
export function fieldIssues(content: string, previewed: string | undefined, issues: readonly DefinitionIssue[]): ReadonlyMap<string, DefinitionIssue> {
	const found = new Map<string, DefinitionIssue>();
	const now = readForm(content);
	const then = previewed === undefined ? null : readForm(previewed);
	if (now.state !== "ready" || then?.state !== "ready") return found;
	const before = new Map(then.groups.flatMap(({ fields }) => fields).map((field) => [field.id, field.value]));
	for (const { id, value } of now.groups.flatMap(({ fields }) => fields)) {
		if (before.get(id) !== value) continue;
		const matching = issues.filter((issue) => draftField(then, issue) === id);
		const issue = matching.find(({ severity }) => severity === "error") ?? matching[0];
		if (issue) found.set(id, issue);
	}
	return found;
}

/** `Kind namespace/name` of every definition in the files, as far as they can be read. */
export function draftTitle(files: readonly { content: string }[]): string | null {
	for (const { content } of files) {
		const documents = parseAllDocuments(content);
		if (!Array.isArray(documents)) continue;
		for (const document of documents) {
			const value: unknown = document.toJS();
			if (!isRecord(value) || !isString(value.kind) || !isRecord(value.metadata) || !isString(value.metadata.name)) continue;
			return `${value.kind} ${isString(value.metadata.namespace) ? `${value.metadata.namespace}/` : ""}${value.metadata.name}`;
		}
	}
	return null;
}
