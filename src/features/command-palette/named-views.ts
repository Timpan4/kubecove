import { Bookmark } from "lucide-svelte";
import { type NamedView, namedViewSummary } from "@/lib/named-views";
import type { Category, Result } from "./presentation";

const lower = (text: string) => text.trim().toLowerCase();

/** Whether `query` is the whole name of a saved view, so that view is what the user asked for. */
export function namesView(views: readonly NamedView[], query: string): boolean {
	return views.some(({ name }) => lower(name) === lower(query));
}

/** Moves the views above every other result, so Enter opens the view whose exact name was typed. */
export function viewsFirst<Group extends { category: Category }>(groups: readonly Group[]): Group[] {
	return [...groups.filter(({ category }) => category === "Views"), ...groups.filter(({ category }) => category !== "Views")];
}

/** One row per saved view that matches. A view with exactly the typed name is first. */
export function namedViewResults(views: readonly NamedView[], query: string, open: (view: NamedView) => void): Result[] {
	const term = lower(query);
	const matches = views.filter(({ name }) => lower(name).includes(term));
	const exact = matches.filter(({ name }) => lower(name) === term);
	return [...exact, ...matches.filter((view) => !exact.includes(view))].map((view) => ({
		id: `view:${view.id}`, label: `Named view ${view.name}`, title: view.name, icon: Bookmark, meta: ["Named view"],
		description: "Open this saved view. It reads the cluster again.", fields: { Scope: namedViewSummary(view) },
		open: "Open view", run: () => open(view),
	}));
}

/** The actions that open the named views dialog. */
export function namedViewActions(query: string, show: () => void): Result[] {
	const term = lower(query);
	return [
		["save", "Save current view", "Save the resource browser's search, filters and scope."],
		["manage", "Manage named views", "Open, rename or delete saved views."],
	].filter(([, title]) => title.toLowerCase().includes(term)).map(([id, title, description]) => ({
		id: `action:named-views:${id}`, label: title, title, icon: Bookmark, meta: [], description, fields: {}, open: "Open", run: show,
	}));
}
