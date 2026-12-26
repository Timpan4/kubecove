import { GITOPS_ADMIN_MODES } from "../../src/lib/tauri-dev-mock-gitops-admin";
import { boolean, object, oneOf, string, strings, type StepParsers, withOptional } from "./contract-values";

const PROVIDERS = ["Argo CD", "Flux"] as const;
const PURPOSES = ["Bootstrap", "Upgrade", "Recovery"] as const;
const CHOICES = ["Type", "Orphan monitoring", "Credential Secret"] as const;
const FIELDS = ["Name", "URL", "API server URL", "Description", "Source repositories", "Destinations", ...CHOICES] as const;
const provider = <Value>(value: Value) => oneOf(PROVIDERS, value, "a provider");

/** Parity steps. Argo CD and Flux administration (ADR 0054). */
export const gitopsAdminSteps = {
	/** Switches the mock and rereads the open Administration page through its Refresh button. */
	configureGitOpsAdmin: (item) => ({ mode: oneOf(GITOPS_ADMIN_MODES, item.mode, "an administration mode") }),
	/** `cause` is the group's label, `affected` its count text. */
	expectSharedFailure: (item) => withOptional(
		{ provider: provider(item.provider), cause: string(item.cause), affected: string(item.affected), message: string(item.message) },
		{ hidden: item.hidden === undefined ? undefined : string(item.hidden), since: item.since === undefined ? undefined : string(item.since) },
	),
	expectNoSharedFailures: (item) => ({ provider: provider(item.provider) }),
	toggleSharedFailure: (item) => ({ provider: provider(item.provider), cause: string(item.cause), expanded: boolean(item.expanded) }),
	/** Every consumer listed under an open cause, as `Kind namespace/name`, in order. */
	expectAffectedConsumers: (item) => ({ provider: provider(item.provider), cause: string(item.cause), consumers: strings(item.consumers, false) }),
	/** Every independent failure of the provider, as `Kind namespace/name`, in order. */
	expectIndependentFailures: (item) => ({ provider: provider(item.provider), consumers: strings(item.consumers, false) }),
	openAffectedConsumer: (item) => ({ provider: provider(item.provider), cause: string(item.cause), consumer: string(item.consumer) }),
	/** The panel shows only this reason: no row and no action. */
	expectAdministrationDenied: (item) => ({ provider: provider(item.provider), reason: string(item.reason) }),
	/** `facts` are parts of the row's accessible name. */
	expectAdministrationRow: (item) => ({ provider: provider(item.provider), section: string(item.section), name: string(item.name), facts: strings(item.facts, false) }),
	/** Every line below the row, in order. They are not part of its accessible name. */
	expectAdministrationNotes: (item) => ({ provider: provider(item.provider), section: string(item.section), name: string(item.name), notes: strings(item.notes, false) }),
	expectNoAdministrationSection: (item) => ({ provider: provider(item.provider), section: string(item.section) }),
	/** Chooses an action in one row, which starts its review. */
	reviewAdministration: (item) => ({ section: string(item.section), name: string(item.name), label: string(item.label) }),
	/** Presses a section or row button that opens a form with the same name. */
	openAdministrationForm: (item) => ({ form: string(item.form) }),
	/** Fields by label. A choice names its option. */
	fillAdministrationForm: (item) => ({ form: string(item.form), fields: Object.entries(object(item.fields)).map(([label, value]) => ({ label: oneOf(FIELDS, label, "a form field"), value: string(value) })) }),
	/** `enter` names a text field: Enter in it submits instead of the button. */
	submitAdministrationForm: (item) => withOptional({ form: string(item.form) }, { enter: item.enter === undefined ? undefined : oneOf(FIELDS, item.enter, "a form field") }),
	/** The focus returns to the button that opened the form. */
	cancelAdministrationForm: (item) => ({ form: string(item.form) }),
	/** What the form says before the change, or about its credential Secret. */
	expectAdministrationFormNote: (item) => ({ form: string(item.form), text: string(item.text) }),
	/** Refused before a review: no dialog opens. */
	expectAdministrationFormError: (item) => ({ form: string(item.form), text: string(item.text) }),
	/** The run started, so the form is gone. */
	expectNoAdministrationForm: (item) => ({ form: string(item.form) }),
	/** The shared Plan review shows the object, the effect and every line that names what uses it. */
	expectAdministrationReview: (item) => ({ object: string(item.object), effect: string(item.effect), uses: strings(item.uses, true) }),
	exportFluxAdministration: (item) => withOptional(
		{ purpose: oneOf(PURPOSES, item.purpose, "an export purpose") },
		{ version: item.version === undefined ? undefined : string(item.version) },
	),
	/** Without `path` there is no file and no download, only the steps. */
	expectFluxAdministrationExport: (item) => withOptional(
		{ repository: string(item.repository), notice: string(item.notice), step: string(item.step) },
		{ path: item.path === undefined ? undefined : string(item.path) },
	),
	/** Saves one file and compares its name. */
	downloadFluxAdministrationFile: (item) => ({ path: string(item.path), name: string(item.name) }),
} satisfies StepParsers;
