import { noPayload, string, type StepParsers, withOptional } from "./contract-values";

/** Steps on the "Used by" section of an open source's Details tab. */
export const sourceConsumersSteps = {
	/** `findConsumers` asks for the lookup an Argo CD object does not start by itself. */
	findConsumers: noPayload,
	expectConsumers: (item) => withOptional(
		{ summary: string(item.summary) },
		{ origin: item.origin === undefined ? undefined : string(item.origin) },
	),
	/** `basis` covers the whole chain. `line` is one whole line below it: a step, a note, a field or the UID. */
	expectConsumer: (item) => ({ context: string(item.context), object: string(item.object), state: string(item.state), basis: string(item.basis), line: string(item.line) }),
	expectConsumersGap: (item) => ({ text: string(item.text) }),
	expectConsumersNote: (item) => ({ text: string(item.text) }),
	/** Nothing in the section says that the source has no consumers. */
	expectConsumersNotRuledOut: noPayload,
	expectConsumersFailure: (item) => ({ title: string(item.title) }),
	retryConsumers: noPayload,
	openConsumer: (item) => ({ context: string(item.context), object: string(item.object) }),
	expectConsumersFit: noPayload,
} satisfies StepParsers;
