# command-palette

Global ⌘K (macOS) / Ctrl+K (Windows, Linux) search-and-jump palette. Searches
static navigation targets (sidebar sections and curated kinds, Settings,
Workspaces), cluster namespaces, and resources from the cached resources
queries for the active cluster (warmed with the same query `ResourceBrowser`
runs, no dedicated backend command). Selection dispatches through the Svelte
workspace shell; open state lives in the Svelte command palette component.

The saved views of the open workspace appear as "Named view" entries, next to actions
that save the current view and manage the saved ones. Opening one reads the
cluster again through the resource browser. A query that is exactly a view's name
puts the views above the resources, so Enter opens that view.

Alt+↑ and Alt+↓ (Option on macOS) cycle through filters without clearing
the query. All shows actions and views until a query is entered. The Resources and
Namespaces filters can browse the existing index without a query. Preview
(Alt+P or Option+P) shows the highlighted target using the same result data.
With Preview open, clicking selects a result. Enter or the preview button
opens it through the normal guarded path. Escape hides Preview first.
