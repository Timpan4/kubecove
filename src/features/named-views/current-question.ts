import { parseResourceQuery } from "@/features/resources/resourceQuery";
import { isCustomResourceKind, sameKinds } from "@/lib/kind-identity";
import type { NamedViewQuestion } from "@/lib/named-views";
import type { PathStateResourceBrowserState } from "@/lib/path-state";
import { isPrinterSortColumn } from "@/lib/printer-columns";

type BrowserQuestion = Pick<PathStateResourceBrowserState,
	"search" | "selectedKinds" | "sortColumn" | "sortDesc" | "healthFilter" | "gitOpsFilter" | "contextFilter" | "selectedNamespaces">;

export interface QuestionSource {
	/** The resource browser's state, or null while another page shows. */
	browser: PathStateResourceBrowserState | null;
	contexts: readonly string[];
	/** The namespaces that limit the rows while a view is open. Empty means no limit. */
	namespaceLimits: readonly string[];
	applicationFocused: boolean;
	temporaryContext: boolean;
	/** Every kind is selected, but the clusters' kinds are not all known. */
	kindsIncomplete: boolean;
}

/** What "Save current view" would store, or why it cannot be saved. */
export type CurrentQuestion = { question: NamedViewQuestion; blocked: null } | { question: null; blocked: string };

const blocked = (reason: string): CurrentQuestion => ({ question: null, blocked: reason });

/** The question the browser shows, whether or not it can be saved. */
function shownQuestion(browser: BrowserQuestion, contexts: readonly string[], namespaceLimits: readonly string[]): NamedViewQuestion {
	// Under a limit, "All" shows the workspace's own namespaces, so they are the scope shown.
	const namespaces = browser.selectedNamespaces.length ? browser.selectedNamespaces : [...namespaceLimits];
	return {
		search: browser.search.trim(),
		kinds: browser.selectedKinds,
		sort: { column: browser.sortColumn, desc: browser.sortDesc },
		health: browser.healthFilter,
		gitOpsOwner: browser.gitOpsFilter || null,
		contexts: browser.contextFilter.length ? contexts.filter((context) => browser.contextFilter.includes(context)) : [...contexts],
		allNamespaces: namespaces.length === 0,
		namespaces,
	};
}

export function currentQuestion({ browser, contexts, namespaceLimits, applicationFocused, temporaryContext, kindsIncomplete }: QuestionSource): CurrentQuestion {
	if (!browser) return blocked("Open Resources to save the current view.");
	if (temporaryContext) return blocked("Go back to the workspace's own cluster context to save a view.");
	if (applicationFocused) return blocked("A view cannot keep an Argo CD Application's focus. Open Resources to save a view.");
	if (!browser.selectedKinds.length) return blocked("Select at least one kind to save a view.");
	if (kindsIncomplete) return blocked("The clusters' kinds are not all known yet, so a view cannot keep all of them.");
	if (parseResourceQuery(browser.search).error) return blocked("Fix the search filter to save a view.");
	const question = shownQuestion(browser, contexts, namespaceLimits);
	if (!question.contexts.length) return blocked("None of the selected contexts is in this workspace.");
	return { blocked: null, question };
}

function sameNames(left: readonly string[], right: readonly string[]): boolean {
	const names = new Set(left);
	return names.size === new Set(right).size && right.every((name) => names.has(name));
}

/**
 * Whether the browser asks something else than the opened view. What the
 * workspace or the clusters no longer have is not a change: the view's notices
 * name it.
 */
export function viewChanged(view: NamedViewQuestion, { browser, contexts, namespaceLimits, customResourcesEnabled, sortLost }: {
	browser: BrowserQuestion;
	contexts: readonly string[];
	namespaceLimits: readonly string[];
	customResourcesEnabled: boolean;
	/** No row that was read has the saved sort column, or the rows are not read yet. */
	sortLost: boolean;
}): boolean {
	const shown = shownQuestion(browser, contexts, namespaceLimits);
	const fellBackToName = sortLost && isPrinterSortColumn(view.sort.column) && shown.sort.column === "name" && !shown.sort.desc;
	return shown.search !== view.search.trim()
		|| shown.health !== view.health
		|| shown.gitOpsOwner !== view.gitOpsOwner
		|| (!fellBackToName && (shown.sort.column !== view.sort.column || shown.sort.desc !== view.sort.desc))
		|| !sameKinds(shown.kinds, view.kinds.filter((kind) => customResourcesEnabled || !isCustomResourceKind(kind)))
		|| !sameNames(shown.contexts, view.contexts.filter((context) => contexts.includes(context)))
		|| !sameNames(shown.namespaces, view.allNamespaces ? namespaceLimits : view.namespaces);
}
