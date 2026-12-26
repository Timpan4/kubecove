import { GITOPS_DEFINITION_STATES } from "../../src/lib/tauri-dev-mock-gitops-definitions";
import { boolean, count, noPayload, oneOf, string, strings, type StepParsers, withOptional } from "./contract-values";

/** Parity steps. Drafts and reviewed changes of Argo CD and Flux definitions (ADR 0051). The dialog is named "Definition draft". */
export const gitopsDefinitionsSteps = {
	/** Scripts what the next preview, review and start meet. Resets the write count. */
	configureGitopsDefinitions: (item) => ({ state: oneOf(GITOPS_DEFINITION_STATES, item.state, "a GitOps definition state") }),
	/** Objects that Kubernetes was asked to change since the last setup. */
	expectDefinitionWrites: (item) => ({ count: count(item.count) }),
	/** "New definition" on the open GitOps list, then one template. */
	startDefinitionDraft: (item) => ({ template: string(item.template) }),
	/** "Edit definition" in the details of the open GitOps object. */
	openDefinition: noPayload,
	closeDefinition: noPayload,
	/** One template button on the Definitions page. */
	startDefinitionFromPage: (item) => ({ template: string(item.template) }),
	/** The open drafts of the Definitions page, by title. An empty list shows "No drafts". */
	expectDefinitionDrafts: (item) => ({ drafts: strings(item.drafts, true) }),
	openDefinitionDraft: (item) => ({ draft: string(item.draft) }),
	discardDefinitionDraft: (item) => ({ draft: string(item.draft) }),
	/** Types into one field of the draft, which writes the YAML. */
	setDefinitionField: (item) => ({ label: string(item.label), value: string(item.value) }),
	/** The value of one field, and what the validation says at it. Without `error` nothing may be said. */
	expectDefinitionField: (item) => withOptional({ label: string(item.label), value: string(item.value) }, { error: item.error === undefined ? undefined : string(item.error) }),
	/** One whole line of the YAML of the selected file. */
	expectDefinitionYaml: (item) => ({ line: string(item.line) }),
	/** An edit dropped the preview, so nothing can be reviewed or exported. */
	expectNoDefinitionPreview: noPayload,
	/** Where the definition is really changed. With a parent, "Review" is not offered. */
	expectDefinitionRoute: (item) => ({ text: string(item.text) }),
	openDefinitionParent: (item) => ({ object: string(item.object) }),
	/** Replaces text in one draft file, which selects the file first. */
	editDefinition: (item) => ({ file: string(item.file), from: string(item.from), to: string(item.to) }),
	/** "Use the connected Argo CD server" of the draft. */
	setDefinitionServer: (item) => ({ on: boolean(item.on) }),
	/** The choice shows only while a connected server is offered. Without one it is off. */
	expectDefinitionServer: (item) => ({ offered: boolean(item.offered), on: boolean(item.on) }),
	previewDefinition: noPayload,
	/** `status` is "Complete preview" or "Partial preview". */
	expectDefinitionPreview: (item) => ({ status: string(item.status), context: string(item.context) }),
	/** Every line under one heading of the preview, in order. `note` says what the list leaves out. */
	expectDefinitionSection: (item) => withOptional({ section: string(item.section), lines: strings(item.lines, false) }, { note: item.note === undefined ? undefined : string(item.note) }),
	/** `basis` names how the difference is known. A withheld difference shows its reason and no patch. */
	expectDefinitionDifference: (item) => withOptional(
		{ object: string(item.object), basis: string(item.basis) },
		{
			lines: item.lines === undefined ? undefined : strings(item.lines, false),
			withheld: item.withheld === undefined ? undefined : string(item.withheld),
		},
	),
	/** The draft can be exported and not applied. The line below the buttons says why. */
	expectDefinitionExportOnly: (item) => ({ reason: string(item.reason) }),
	/** Exports the draft and reads the file names it wrote. */
	exportDefinition: (item) => ({ files: strings(item.files, false) }),
	/** Opens "Retire" for the open definition and picks one way. */
	chooseDefinitionRetirement: (item) => ({ mode: string(item.mode) }),
	reviewDefinition: noPayload,
	/** The objects of the shared Plan review, each as `Operation: Kind namespace/name`. */
	expectDefinitionReview: (item) => withOptional({ items: strings(item.items, false) }, { notices: item.notices === undefined ? undefined : strings(item.notices, false) }),
	expectDefinitionError: (item) => ({ text: string(item.text) }),
	startDefinitionPlan: noPayload,
	/** The run as the shared Plan view shows it, each item as `State: Kind namespace/name`. */
	expectDefinitionRun: (item) => ({ status: string(item.status), items: strings(item.items, false) }),
} satisfies StepParsers;
