import type { JsonObject } from "../../src/lib/types";
import { type StepParsers, noPayload, oneOf, string, strings } from "./contract-values";

const via = (item: JsonObject) => oneOf(["pointer", "keyboard"] as const, item.via ?? "pointer", "how a control is used");

/** Sections of the Details tab, named by the title they show. */
export const detailsCompositionSteps = {
	/** Exactly these sections, from top to bottom. The incident summary counts as one. */
	expectSections: (item) => ({ sections: strings(item.sections, false) }),
	/** Shows the facts behind a section that keeps them closed. */
	openEvidence: (item) => ({ section: string(item.section), via: via(item) }),
	/** One section contains the text once, and no other section repeats it. */
	expectStatedOnce: (item) => ({ section: string(item.section), text: string(item.text) }),
	/** The section contains the text, whatever the others say. */
	expectSectionText: (item) => ({ section: string(item.section), text: string(item.text) }),
	/** The section leaves the text to another one. */
	expectSectionOmits: (item) => ({ section: string(item.section), text: string(item.text) }),
	/** Uses the link in `section` that names `target` instead of repeating it, and arrives there. */
	followSectionLink: (item) => ({ section: string(item.section), text: string(item.text), target: string(item.target), via: via(item) }),
	expectSectionAtTop: (item) => ({ section: string(item.section) }),
	/** The Logs tab reads the run before the container's last restart. */
	expectPreviousLogs: noPayload,
} satisfies StepParsers;
