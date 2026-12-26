<script lang="ts">
	import { ArrowDown, ArrowUp, CornerDownLeft, Network, PanelRightClose, PanelRightOpen, X } from "lucide-svelte";
	import { tick } from "svelte";
	import { MediaQuery } from "svelte/reactivity";
	import { highlightSegments } from "@/features/resource-detail/log-structure";
	import {
		Command, CommandGroup, CommandInput, CommandItem, CommandList,
		Dialog, DialogContent, DialogDescription, DialogTitle,
	} from "@/components/ui/svelte";
	import { filters, type PaletteFilter, type Category, type Result } from "./presentation";

	let {
		query = $bindable(), filter = $bindable(), context, groups, close,
	}: {
		query: string;
		filter: PaletteFilter;
		context: string;
		groups: { category: Category; items: Result[] }[];
		close: () => void;
	} = $props();

	const shortcut = /Mac/i.test(globalThis.navigator?.userAgent ?? "") ? "⌥ P" : "Alt + P";
	const compact = new MediaQuery("width < 40rem");
	const inputId = $props.id();
	const previewId = `${inputId}-preview`;
	let selected = $state("");
	let preview = $state(false);
	const active = $derived.by(() => {
		for (const group of groups) {
			const match = group.items.find((row) => row.id === selected);
			if (match) return match;
		}
		return groups[0]?.items[0];
	});
	const expanded = $derived(preview && !!active);
	const colors = {
		Resources: "bg-teal-400/10 text-teal-700 dark:text-[color:var(--kc-palette-resources)]",
		Namespaces: "bg-amber-400/10 text-amber-700 dark:text-[color:var(--kc-palette-namespaces)]",
		Views: "bg-violet-400/10 text-violet-700 dark:text-[color:var(--kc-palette-views)]",
		Actions: "bg-foreground/5 text-muted-foreground",
	};

	function focusSearch() {
		document.getElementById(inputId)?.focus({ preventScroll: true });
	}

	function updateSearch(value: string, category = filter) {
		selected = "";
		query = value;
		filter = category;
		focusSearch();
	}

	async function togglePreview() {
		if (!active) return;
		preview = !preview;
		await tick();
		focusSearch();
		document.getElementById(inputId)?.closest('[role="dialog"]')
			?.querySelector('[role="option"][aria-selected="true"]')?.scrollIntoView({ block: "nearest" });
	}

	function keys(event: KeyboardEvent) {
		if (event.isComposing || event.keyCode === 229) return;
		// Native buttons handle Enter themselves. Keep it from reaching the list as well.
		if (event.key === "Enter" && event.target instanceof HTMLButtonElement) {
			event.stopPropagation();
			return;
		}
		const altOnly = event.altKey && !event.shiftKey && !event.metaKey && !event.ctrlKey;
		if (altOnly && (event.key === "ArrowUp" || event.key === "ArrowDown")) {
			event.preventDefault();
			event.stopPropagation();
			const step = event.key === "ArrowDown" ? 1 : -1;
			updateSearch(query, filters[(filters.indexOf(filter) + step + filters.length) % filters.length]);
		} else if (altOnly && event.code === "KeyP") {
			event.preventDefault();
			event.stopPropagation();
			void togglePreview();
		} else if (event.key === "Enter" && event.target instanceof HTMLInputElement && expanded) {
			event.preventDefault();
			event.stopPropagation();
			active?.run();
		}
	}

	function escape(event: KeyboardEvent) {
		if (!expanded) return;
		event.preventDefault();
		preview = false;
		focusSearch();
	}

	function activate(row: Result) {
		if (!preview) return row.run();
		selected = row.id;
		focusSearch();
	}
</script>

<Dialog open={true} onOpenChange={(open: boolean) => { if (!open) close(); }}>
	<DialogContent
		class={`w-[calc(100%-24px)] grid-rows-[minmax(0,1fr)] overflow-hidden rounded-[15px] p-0 h-[min(518px,calc(100dvh-24px))] max-sm:h-[min(534px,calc(100dvh-16px))] ${expanded ? "max-w-[776px]" : "max-w-[616px]"}`}
		onEscapeKeydown={escape}
		onkeydowncapture={keys}
	>
		<DialogTitle class="sr-only">Search</DialogTitle>
		<DialogDescription class="sr-only">Search views, namespaces, resources, and actions</DialogDescription>
		<Command
			class="min-h-0 rounded-none bg-popover dark:bg-[var(--kc-palette-panel)] dark:text-[color:var(--kc-palette-text)]"
			value={active?.id ?? ""}
			onValueChange={(id: string) => { selected = id; }}
			shouldFilter={false}
			disablePointerSelection={true}
			loop={true}
		>
			<div class="flex h-[52px] shrink-0 items-center gap-2 pe-4 pt-1 max-sm:gap-1 max-sm:pe-2">
				<div class="min-w-0 flex-1">
					<CommandInput
						id={inputId}
						value={query}
						class="min-w-0 text-base"
						aria-label="Search views, namespaces, resources, and actions"
						oninput={(event: Event) => { if (event.currentTarget instanceof HTMLInputElement) updateSearch(event.currentTarget.value); }}
						placeholder={compact.current ? "Search…" : "Search commands, views, and resources…"}
					/>
				</div>
				{#if query}
					<button type="button" class="p-1 text-muted-foreground hover:text-foreground" aria-label="Clear search" onclick={() => updateSearch("")}><X size={16} /></button>
				{/if}
				<button
					type="button" aria-expanded={expanded} aria-controls={expanded ? previewId : undefined} aria-keyshortcuts="Alt+P"
					aria-label={expanded ? "Hide preview" : "Preview"} disabled={!active}
					onclick={togglePreview}
					class="flex h-[30px] shrink-0 items-center gap-1.5 rounded-md border bg-foreground/5 ps-2 pe-1 text-xs font-medium hover:bg-foreground/10 aria-expanded:border-blue-400/40 aria-expanded:bg-blue-400/15 aria-expanded:text-blue-700 disabled:opacity-50 max-sm:h-9 max-sm:px-2 dark:aria-expanded:text-[color:var(--kc-palette-expanded)]"
				>
					{#if expanded}<PanelRightClose size={15} />{:else}<PanelRightOpen size={15} />{/if}
					<span class={query ? "max-sm:hidden" : ""}>{expanded ? "Hide preview" : "Preview"}</span>
					<span class="max-sm:hidden"><kbd aria-hidden="true">{shortcut}</kbd></span>
				</button>
				<button type="button" class="p-1" aria-label="Close command palette" onclick={close}><kbd>Esc</kbd></button>
			</div>
			<div class="flex h-[43px] shrink-0 overflow-x-auto border-b px-3 max-sm:justify-between max-sm:px-1" role="group" aria-label="Filter results" aria-keyshortcuts="Alt+ArrowUp Alt+ArrowDown">
				{#each filters as category}
					<button type="button" aria-pressed={category === filter} onclick={() => updateSearch(query, category)}
						class="border-b-2 border-transparent px-3 text-xs font-medium text-muted-foreground hover:text-foreground aria-pressed:border-current aria-pressed:text-blue-700 max-sm:px-1 max-sm:text-label dark:aria-pressed:text-[color:var(--kc-palette-accent)]">
						{category}
					</button>
				{/each}
			</div>
			<div class="flex min-h-0 flex-1 max-sm:flex-col">
				<CommandList class="[scrollbar-width:thin] min-h-0 min-w-0 max-h-none flex-1 overscroll-contain px-2 py-0.5">
					{#each groups as group (group.category)}
						{@const heading = group.category === "Views" ? "Go to" : group.category}
						<CommandGroup value={heading} class="py-0 not-first:mt-[7px] not-first:border-t">
							<div role="group" aria-label={heading}>
								{#if filter === "All"}
									<div class="flex h-[35px] items-center px-[11px] pt-1 text-xs font-medium text-muted-foreground">{heading}</div>
								{/if}
								{#each group.items as row (row.id)}
									{@const chosen = active?.id === row.id}
									{@const stacked = (group.category === "Resources" && (expanded || compact.current)) || (group.category === "Actions" && compact.current && row.meta.length > 0)}
									<CommandItem value={row.id} aria-label={row.label} title={row.label} onSelect={() => activate(row)}
										class={`min-h-[43px] cursor-pointer gap-3 rounded-[7px] border px-2.5 py-1 text-sm ${chosen ? "border-blue-400/30 bg-blue-400/15 dark:border-[var(--kc-palette-stroke)] dark:bg-[var(--kc-palette-selection)]" : "border-transparent hover:bg-foreground/5"}`}>
										<span class={`grid size-[27px] shrink-0 place-items-center rounded-[7px] ${colors[group.category]}`}>
											<row.icon size={17} strokeWidth={1.75} />
										</span>
										<span class={`flex min-w-0 flex-1 gap-1 ${stacked ? "flex-col" : "items-center"}`}>
											<span class="truncate max-w-full">
												{#each highlightSegments(row.title, query.trim()) as part}
													{#if part.match}<mark class="bg-transparent font-semibold text-blue-700 dark:text-[color:var(--kc-palette-accent)]">{part.text}</mark>{:else}{part.text}{/if}
												{/each}
											</span>
											{#if row.meta.length && (!expanded || group.category !== "Namespaces")}
												<span class={`truncate text-xs ${stacked ? "max-w-full" : "ms-auto max-w-[60%]"} ${chosen ? "dark:text-[color:var(--kc-palette-hint)]" : "text-muted-foreground"}`}>
													{#each row.meta as part, index}{#if index}{" / "}{/if}<span>{part}</span>{/each}
												</span>
											{/if}
										</span>
										{#if chosen && !expanded}<CornerDownLeft size={15} class="shrink-0 text-blue-700 dark:text-[color:var(--kc-palette-accent)]" />{/if}
									</CommandItem>
								{/each}
							</div>
						</CommandGroup>
					{/each}
					{#if !active}
						<div role="status" class="py-6 text-center text-sm text-muted-foreground">
							<p>No results found.</p>
							<button type="button" class="mt-3 p-1 text-blue-700 dark:text-[color:var(--kc-palette-accent)]" onclick={() => updateSearch("", "All")}>Reset search</button>
						</div>
					{/if}
				</CommandList>
				{#if expanded && active}
					<section id={previewId} aria-label="Selection preview" aria-live="polite" class="flex w-[46%] flex-col gap-2 overflow-y-auto border-s bg-foreground/[.015] p-5 max-sm:grid max-sm:max-h-[55%] max-sm:w-full max-sm:grid-cols-[minmax(0,1fr)_auto] max-sm:border-s-0 max-sm:border-t max-sm:p-3">
						<active.icon size={26} class="shrink-0 text-blue-700 max-sm:hidden dark:text-[color:var(--kc-palette-accent)]" />
						<h2 class="text-heading font-semibold wrap-anywhere max-sm:self-center max-sm:text-sm">{active.title}</h2>
						<p class="text-body text-muted-foreground max-sm:hidden">{active.description}</p>
						<dl class="text-xs max-sm:col-span-2">
							{#each Object.entries(active.fields) as [name, value]}
								<div class="flex gap-2 border-t py-1.5 max-sm:py-1">
									<dt class="shrink-0 text-muted-foreground">{name}</dt>
									<dd class="ms-auto text-end wrap-anywhere">{value}</dd>
								</div>
							{/each}
						</dl>
						<button type="button" class="mt-auto flex min-h-9 items-center justify-center gap-2 rounded-[7px] bg-[var(--kc-palette-accent)] px-3 text-body font-semibold text-[color:var(--kc-palette-ink)] hover:bg-[var(--kc-palette-hover)] max-sm:col-start-2 max-sm:row-start-1 max-sm:my-auto" onclick={active.run}>
							{active.open}<CornerDownLeft size={15} class="max-sm:hidden" />
						</button>
					</section>
				{/if}
			</div>
			<div class="flex h-[43px] shrink-0 items-center gap-1.5 border-t bg-black/10 px-4 text-xs text-muted-foreground max-sm:px-2 max-sm:text-label">
				<Network size={15} class="shrink-0 text-blue-700 dark:text-[color:var(--kc-palette-accent)]" />
				<span class="me-auto truncate">{context}</span>
				<span class="hidden items-center gap-1.5 sm:flex"><kbd><ArrowUp size={12}/></kbd><kbd><ArrowDown size={12}/></kbd>Navigate</span>
				<span class="flex items-center gap-1 sm:hidden"><kbd>{shortcut}</kbd> Preview</span>
				<kbd><CornerDownLeft size={12}/></kbd>Open
			</div>
		</Command>
	</DialogContent>
</Dialog>

<style>
	kbd {
		display: inline-grid;
		place-items: center;
		min-width: 20px;
		height: 20px;
		padding: 0 4px;
		border: 1px solid var(--border);
		border-radius: 5px;
		background: color-mix(in srgb, currentColor 5%, transparent);
		font: 500 11px var(--font-sans);
		white-space: nowrap;
	}
</style>
