import type { JsonObject } from "../../src/lib/types";
import { type StepParsers, boolean, count, noPayload, oneOf, optionalBoolean, string, strings } from "./contract-values";

const via = (item: JsonObject) => oneOf(["pointer", "keyboard"] as const, item.via, "how a control is used");

/** Saved resource browser views, typed search filters and going back to the table from a row's details. */
export const namedViewsSteps = {
	openNamedViews: (item) => ({ via: via(item) }),
	closeNamedViews: noPayload,
	/** Escape stops an edit first, and closes the dialog when nothing is being edited. */
	escapeNamedViews: (item) => ({ open: boolean(item.open) }),
	saveNamedView: (item) => ({ name: string(item.name), via: via(item) }),
	openNamedView: (item) => ({ name: string(item.name), via: via(item) }),
	/** Leaves the new name typed but not saved when `save` is false. */
	renameNamedView: (item) => ({ name: string(item.name), to: string(item.to), save: boolean(item.save), via: via(item) }),
	deleteNamedView: (item) => ({ name: string(item.name), via: via(item) }),
	/** The dialog's views in order. */
	expectNamedViews: (item) => ({ names: strings(item.names, true) }),
	/** A status, error or reason in the dialog. */
	expectNamedViewsText: (item) => ({ text: string(item.text) }),
	expectNoNamedViewsText: (item) => ({ text: string(item.text) }),
	/** The opened view on the Resources page, with everything it could not show, and whether it was changed since. */
	expectNamedViewNotice: (item) => ({ name: string(item.name), notices: strings(item.notices, true), changed: optionalBoolean(item.changed) ?? false }),
	/** Reopens the changed view from its notice. */
	restoreNamedView: (item) => ({ via: via(item) }),
	expectNoNamedViewNotice: noPayload,
	chooseQueryPreset: (item) => ({ name: string(item.name), via: via(item) }),
	/** The typed filters shown under the search box, in order. */
	expectQueryFilters: (item) => ({ terms: strings(item.terms, true) }),
	removeQueryFilter: (item) => ({ term: string(item.term), via: via(item) }),
	/** An error or a scope hint of the typed filters. */
	expectQueryText: (item) => ({ text: string(item.text) }),
	scrollResourceTable: (item) => ({ top: count(item.top) }),
	expectResourceTableScroll: (item) => ({ top: count(item.top) }),
	/** The row whose details closed last is marked and has focus. */
	expectRowReturned: (item) => ({ kind: string(item.kind), namespace: string(item.namespace), name: string(item.name) }),
} satisfies StepParsers;
