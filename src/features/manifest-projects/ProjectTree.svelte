<script lang="ts">
	import { Button } from "@/components/ui/svelte";
	import { ChevronRight, FileText, Folder } from "lucide-svelte";
	import { SvelteSet } from "svelte/reactivity";
	import AreaSection from "@/components/AreaSection.svelte";
	import type { ManifestDiagnostic } from "@/lib/manifest-projects-types";
	import { plural } from "./manifest-model";
	import { manifestProject, type OpenProject } from "./project-store.svelte";

	let { project, diagnostics }: { project: OpenProject; diagnostics: readonly ManifestDiagnostic[] } = $props();

	const SKIPPED_SHOWN = 20;
	const closed = new SvelteSet<string>();
	const problems = $derived.by(() => {
		const counts = new Map<string, number>();
		for (const { origin, severity } of diagnostics) if (origin && severity !== "info") counts.set(origin.path, (counts.get(origin.path) ?? 0) + 1);
		return counts;
	});

	type Row = { type: "directory" | "file"; path: string; name: string; depth: number };
	/** Files come sorted by path, so a directory starts at its first file. */
	const rows = $derived.by(() => {
		const found: Row[] = [];
		const seen = new Set<string>();
		for (const { path } of project.files) {
			const segments = path.split("/");
			const name = segments.pop() ?? path;
			let directory = "";
			let hidden = false;
			segments.forEach((segment, depth) => {
				directory = directory ? `${directory}/${segment}` : segment;
				if (!hidden && !seen.has(directory)) found.push({ type: "directory", path: directory, name: segment, depth });
				seen.add(directory);
				hidden ||= closed.has(directory);
			});
			if (!hidden) found.push({ type: "file", path, name, depth: segments.length });
		}
		return found;
	});
	const row = "h-auto justify-start px-0 flex w-full min-w-0 cursor-pointer items-center gap-1.5 rounded-sm py-1 pr-1 text-left hover:bg-accent/40 focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-ring";
</script>

<AreaSection title="Project files">
	<ul class="flex max-h-64 flex-col xl:max-h-[60vh] overflow-y-auto">
		{#each rows as { type, path, name, depth } (`${type}:${path}`)}
			<li>
				{#if type === "directory"}
					<Button variant="ghost" type="button" class={row} style={`padding-left: ${depth * 0.75}rem`} aria-label={path} aria-expanded={!closed.has(path)}
						onclick={() => { if (!closed.delete(path)) closed.add(path); }}>
						<ChevronRight class={`size-3 shrink-0 ${closed.has(path) ? "" : "rotate-90"}`} aria-hidden="true" />
						<Folder class="size-3.5 shrink-0 text-muted-foreground" aria-hidden="true" /><span class="min-w-0 truncate" title={path}>{name}</span>
					</Button>
				{:else}
					{@const count = problems.get(path) ?? 0}
					{@const open = manifestProject.source?.path === path}
					<Button variant="ghost" type="button" class={`${row} ${open ? "bg-accent/60" : ""}`} style={`padding-left: ${depth * 0.75 + 0.25}rem`} aria-label={path} aria-current={open || undefined}
						aria-describedby={count || manifestProject.changed(path) ? `project-file-${path}` : undefined} onclick={() => manifestProject.show({ path })}>
						<FileText class="size-3.5 shrink-0 text-muted-foreground" aria-hidden="true" /><span class="min-w-0 flex-1 truncate" title={path}>{name}</span>
						<span id={`project-file-${path}`} class="flex shrink-0 gap-1.5">
							{#if manifestProject.changed(path)}<span class="text-sky-700 dark:text-sky-300">Changed</span>{/if}
							{#if count}<span class="text-amber-700 dark:text-amber-300">{plural(count, "problem")}</span>{/if}
						</span>
					</Button>
				{/if}
			</li>
		{/each}
	</ul>
	{#if project.skipped.length}
		<details>
			<summary class="cursor-pointer text-muted-foreground">{plural(project.skipped.length, "file")} left out</summary>
			<ul class="mt-1.5 flex flex-col gap-1">
				{#each project.skipped.slice(0, SKIPPED_SHOWN) as { path, reason } (path)}
					<li class="wrap-anywhere"><span class="font-mono">{path}</span> <span class="text-muted-foreground">{reason}</span></li>
				{/each}
				{#if project.skipped.length > SKIPPED_SHOWN}<li class="text-muted-foreground">And {project.skipped.length - SKIPPED_SHOWN} more.</li>{/if}
			</ul>
		</details>
	{/if}
</AreaSection>
