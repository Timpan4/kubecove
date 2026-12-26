<script lang="ts">
	import { Bookmark } from "lucide-svelte";
	import { tick } from "svelte";
	import { Button, Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle, Input } from "@/components/ui/svelte";
	import { type NamedView, namedViewSummary } from "@/lib/named-views";
	import type { CurrentQuestion } from "./current-question";
	import type { NamedViewsController } from "./namedViews.svelte";

	let { controller, current }: { controller: NamedViewsController; current: CurrentQuestion } = $props();

	const base = $props.id();
	let name = $state("");
	let saveError = $state<string | null>(null);
	let saved = $state("");
	let editing = $state<{ id: string; mode: "rename" | "delete"; name: string; error: string | null } | null>(null);

	function reset() {
		name = "";
		saveError = null;
		saved = "";
		editing = null;
	}

	/** Each operation starts without the messages of the one before it. */
	function clearFeedback() {
		controller.clearError();
		saveError = null;
		saved = "";
		if (editing) editing.error = null;
	}

	async function focus(id: string) {
		await tick();
		document.getElementById(`${base}-${id}`)?.focus();
	}

	function save(event: SubmitEvent) {
		event.preventDefault();
		if (!current.question) return;
		clearFeedback();
		saveError = controller.save(name, current.question);
		saved = saveError ? "" : `Saved view "${name.trim()}".`;
		if (!saveError) name = "";
	}

	function edit(view: NamedView, mode: "rename" | "delete") {
		clearFeedback();
		editing = { id: view.id, mode, name: view.name, error: null };
		void focus(mode === "rename" ? "rename-input" : "delete-confirm");
	}

	function cancel() {
		const stopped = editing;
		editing = null;
		if (stopped) void focus(`${stopped.mode}-${stopped.id}`);
	}

	function rename(event: SubmitEvent) {
		event.preventDefault();
		if (!editing) return;
		clearFeedback();
		const error = controller.rename(editing.id, editing.name);
		if (error) editing = { ...editing, error };
		else {
			saved = `Renamed view to "${editing.name.trim()}".`;
			cancel();
		}
	}

	function openView(view: NamedView) {
		clearFeedback();
		editing = null;
		controller.openView(view);
		// The dialog does not report a close it did not start itself.
		if (!controller.open) reset();
	}

	function remove(view: NamedView) {
		clearFeedback();
		const position = controller.views.findIndex(({ id }) => id === view.id);
		const error = controller.remove(view.id);
		if (error) {
			editing = { id: view.id, mode: "delete", name: view.name, error };
			return;
		}
		saved = `Deleted view "${view.name}".`;
		editing = null;
		const next = controller.views[position] ?? controller.views[position - 1];
		void focus(next ? `open-${next.id}` : current.question ? "name" : "close");
	}
</script>

<Dialog
	open={controller.open}
	onOpenChange={(open: boolean) => { controller.open = open; if (!open) reset(); }}
>
	<DialogContent
		class="max-h-[calc(100dvh-24px)] sm:max-w-[var(--kc-dialog-width)] gap-[var(--kc-panel-inset)] p-[var(--kc-panel-inset)] grid-rows-[auto_auto_minmax(0,1fr)_auto]"
		onEscapeKeydown={(event: KeyboardEvent) => {
			if (!editing) return;
			event.preventDefault();
			cancel();
		}}
	>
		<DialogHeader>
			<DialogTitle>Named views</DialogTitle>
			<DialogDescription>A view keeps the search, filters, kinds, sort, contexts and namespaces. Opening one reads the cluster again.</DialogDescription>
		</DialogHeader>
		<div class="flex min-w-0 flex-col gap-2">
			{#if controller.error}<p role="alert" class="text-xs text-[color:var(--kc-danger)]">{controller.error}</p>{/if}
			<form class="flex min-w-0 items-center gap-2" onsubmit={save}>
				<Input
					id={`${base}-name`} class="h-[var(--kc-control)] min-w-0 flex-1" aria-label="View name" placeholder="View name" autocomplete="off"
					bind:value={name} disabled={!current.question}
					aria-invalid={saveError ? "true" : undefined} aria-describedby={`${base}-save-help`}
				/>
				<Button class="h-[var(--kc-control)]" type="submit" disabled={!current.question}>Save current view</Button>
			</form>
			<p id={`${base}-save-help`} role={saveError ? "alert" : undefined} class={`text-xs ${saveError ? "text-[color:var(--kc-danger)]" : "text-muted-foreground"}`}>
				{saveError ?? (current.question ? namedViewSummary(current.question) : current.blocked)}
			</p>
			<p role="status" class="text-xs text-muted-foreground empty:-mt-2">{saved}</p>
		</div>
		<div class="min-h-0 overflow-y-auto">
			{#if controller.views.length}
				<ul class="flex flex-col divide-y rounded-md border" aria-label="Saved views">
					{#each controller.views as view (view.id)}
						<li class="flex min-w-0 items-center gap-2 p-2">
							{#if editing?.id === view.id && editing.mode === "rename"}
								<form class="flex min-w-0 flex-1 flex-wrap items-center gap-2" onsubmit={rename}>
									<Input
										id={`${base}-rename-input`} class="h-[var(--kc-control)] min-w-0 flex-1" aria-label={`New name for ${view.name}`} autocomplete="off"
										bind:value={editing.name} aria-invalid={editing.error ? "true" : undefined}
										aria-describedby={editing.error ? `${base}-edit-error` : undefined}
									/>
									<Button class="h-[var(--kc-control)]" type="submit" size="sm">Save name</Button>
									<Button type="button" size="sm" variant="outline" onclick={cancel}>Cancel</Button>
									{#if editing.error}<p id={`${base}-edit-error`} role="alert" class="basis-full text-xs text-[color:var(--kc-danger)]">{editing.error}</p>{/if}
								</form>
							{:else if editing?.id === view.id}
								<div role="group" aria-label={`Delete ${view.name}`} class="flex min-w-0 flex-1 flex-wrap items-center gap-2">
									<span class="min-w-0 flex-1 truncate text-xs">Delete view "{view.name}"?</span>
									<Button id={`${base}-delete-confirm`} type="button" size="sm" variant="destructive" onclick={() => remove(view)}>Delete view</Button>
									<Button type="button" size="sm" variant="outline" onclick={cancel}>Cancel</Button>
									{#if editing.error}<p role="alert" class="basis-full text-xs text-[color:var(--kc-danger)]">{editing.error}</p>{/if}
								</div>
							{:else}
								<Button
									id={`${base}-open-${view.id}`} type="button" variant="ghost" class="h-auto min-w-0 flex-1 justify-start gap-2 px-2 py-1 text-left"
									aria-label={`Open view ${view.name}`} aria-describedby={`${base}-summary-${view.id}`} onclick={() => openView(view)}
								>
									<Bookmark data-icon="inline-start" />
									<span class="flex min-w-0 flex-col">
										<span class="truncate">{view.name}</span>
										<span id={`${base}-summary-${view.id}`} class="truncate text-xs font-normal text-muted-foreground" title={namedViewSummary(view)}>{namedViewSummary(view)}</span>
									</span>
								</Button>
								<Button id={`${base}-rename-${view.id}`} type="button" size="sm" variant="ghost" aria-label={`Rename view ${view.name}`} onclick={() => edit(view, "rename")}>Rename</Button>
								<Button id={`${base}-delete-${view.id}`} type="button" size="sm" variant="ghost" aria-label={`Delete view ${view.name}`} onclick={() => edit(view, "delete")}>Delete</Button>
							{/if}
						</li>
					{/each}
				</ul>
			{:else}
				<p class="text-xs text-muted-foreground">No saved views in this workspace.</p>
			{/if}
			{#if controller.unsupported}
				<p class="mt-2 text-xs text-muted-foreground">{controller.unsupported} saved {controller.unsupported === 1 ? "view uses" : "views use"} an unsupported format and {controller.unsupported === 1 ? "is" : "are"} kept.</p>
			{/if}
		</div>
		<div class="flex justify-end">
			<Button id={`${base}-close`} type="button" variant="outline" onclick={() => { controller.open = false; reset(); }}>Close</Button>
		</div>
	</DialogContent>
</Dialog>
