import { type StepParsers, noPayload, oneOf, string } from "./contract-values";

export const storageSteps = {
	/** One claim of the diagnosis, by the binding it reports. */
	expectStorageClaim: (item) => ({ claim: string(item.claim), binding: string(item.binding) }),
	expectStorageFinding: (item) => ({ title: string(item.title), text: string(item.text) }),
	expectNoStorageFinding: noPayload,
	expectStorageRow: (item) => ({
		group: oneOf(["Configured", "Observed", "Unknown"], item.group, "a storage fact group"),
		label: string(item.label),
		value: string(item.value),
	}),
	openStorageObject: (item) => ({ kind: string(item.kind), name: string(item.name) }),
	/** The object the diagnosis opened. Claims and Pods use `expectDetail`. */
	expectClusterStorageDetail: (item) => ({ kind: string(item.kind), name: string(item.name) }),
	refreshStorage: noPayload,
	/** A failure message in the diagnosis: a refused read or an object that is gone. */
	expectStorageError: (item) => ({ text: string(item.text) }),
	expectNoStorageDiagnosis: noPayload,
} satisfies StepParsers;
