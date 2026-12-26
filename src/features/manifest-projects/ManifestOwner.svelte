<script lang="ts">
	import { X } from "lucide-svelte";
	import { untrack } from "svelte";
	import AreaSection from "@/components/AreaSection.svelte";
	import FriendlyError from "@/components/FriendlyError.svelte";
	import { Button, Spinner } from "@/components/ui/svelte";
	import type { ManifestEditRoute, ManifestEvidenceBasis, ManifestOwnership } from "@/lib/manifest-projects-types";
	import type { PlanItemOrigin, PlanObjectRef, PlanSelectedObject } from "@/lib/plans-types";
	import { resolveManifestOwner, type TauriClient } from "@/lib/tauri";
	import { LatestRead } from "./latest-read.svelte";
	import { decisionText, ownerName, ownerRelease, ROUTE_LABELS } from "./manifest-model";
	import { openManifests } from "./navigation";
	import OriginLink from "./OriginLink.svelte";
	import { manifestProject } from "./project-store.svelte";

	let { client, context, object, kubeconfigEnvVar, onOpenObject, onOpenRelease, onChangeLive, onClose }: {
		client: TauriClient;
		context: string;
		object: PlanSelectedObject;
		kubeconfigEnvVar?: string;
		onOpenObject: (object: PlanObjectRef) => void;
		onOpenRelease?: (name: string, namespace: string) => void;
		onChangeLive: () => void;
		onClose: () => void;
	} = $props();

	const BASES = { liveMetadata: "Live object", fieldManager: "Last writer", projectFile: "Open project" } satisfies Record<ManifestEvidenceBasis, string>;
	const read = new LatestRead<ManifestOwnership>();
	const project = $derived(manifestProject.project);

	function resolve() {
		const files = project && [...project.files];
		void read.run(() => resolveManifestOwner(client, { clusterContext: context, object, kubeconfigEnvVar, ...(files && { files }) }));
	}
	$effect(() => {
		// The evidence names files and lines of the project that was sent.
		void project;
		untrack(resolve);
		return () => read.reset();
	});

	function openSource(origin: PlanItemOrigin | undefined) {
		if (origin) manifestProject.show(origin);
		openManifests();
	}
	function action({ kind, available, source, target }: ManifestEditRoute, ownership: ManifestOwnership): (() => void) | null {
		const release = ownerRelease(ownership);
		if (kind === "owningSource" && !target && release && onOpenRelease) return () => onOpenRelease(release.name, release.namespace);
		if (!available) return null;
		if (kind === "localDraft") return () => openSource(source);
		if (kind === "liveChange") return onChangeLive;
		return target ? () => onOpenObject(target) : null;
	}
</script>

<AreaSection title="Change source">
	<div class="flex flex-wrap items-center gap-2">
		<p class="min-w-0 flex-1 text-muted-foreground wrap-anywhere">{project ? `Compared with the open project ${project.label}.` : "No manifest project is open, so only the live object is evidence."}</p>
		<Button type="button" variant="outline" size="sm" disabled={read.pending} onclick={resolve}>Check again</Button>
		<Button type="button" variant="ghost" size="icon-sm" aria-label="Close change source" onclick={onClose}><X /></Button>
	</div>
	{#if read.pending}
		<p role="status" class="flex items-center gap-2 text-muted-foreground"><Spinner />Looking for the source</p>
	{:else if read.error}
		<FriendlyError error={read.error} mode="compact" context={{ fallbackTitle: "Could not look for the source" }} />
	{:else if read.value}
		{@const ownership = read.value}
		<p role="status" class="font-medium wrap-anywhere" data-owner-decision={ownership.decision}>{decisionText(ownership)}</p>
		{#if ownership.decision === "ambiguous"}<p class="text-muted-foreground">KubeCove does not choose one for you. Your draft is kept.</p>{/if}
		{#if ownership.candidates.length}
			<ul class="flex flex-col gap-2" aria-label="Possible sources">
				{#each ownership.candidates as candidate, index (index)}
					<li class="flex min-w-0 flex-col gap-1 rounded-md border p-2" aria-label={ownerName(candidate)}>
						<div class="flex flex-wrap items-baseline gap-x-2"><span class="font-medium wrap-anywhere">{ownerName(candidate)}</span>{#if candidate.source}<OriginLink origin={candidate.source} onOpen={openSource} />{/if}</div>
						<ul class="flex flex-col gap-1">
							{#each candidate.evidence as { basis, detail, field, origin }, position (position)}
								<li class="wrap-anywhere"><span class="text-muted-foreground">{BASES[basis]}:</span> {detail}
									{#if field}<span class="font-mono text-muted-foreground">{field}</span>{/if}
									{#if origin}<OriginLink {origin} onOpen={openSource} />{/if}
								</li>
							{/each}
						</ul>
					</li>
				{/each}
			</ul>
		{/if}
		{#if ownership.gaps.length}
			<ul class="flex flex-col gap-1 text-amber-700 dark:text-amber-300" aria-label="Not known">
				{#each ownership.gaps as gap, index (index)}<li class="wrap-anywhere">{gap}</li>{/each}
			</ul>
		{/if}
		<ul class="flex flex-col gap-2" aria-label="Where to change this">
			{#each ownership.routes as route (route.kind)}
				{@const run = action(route, ownership)}
				<li class="flex min-w-0 flex-wrap items-center gap-2" aria-label={ROUTE_LABELS[route.kind]}>
					<Button type="button" variant="outline" size="sm" disabled={!run} onclick={run}>{ROUTE_LABELS[route.kind]}</Button>
					{#if route.reason && (route.available || !run)}<span class="min-w-0 flex-1 basis-40 text-muted-foreground wrap-anywhere">{route.reason}</span>{/if}
				</li>
			{/each}
		</ul>
	{/if}
</AreaSection>
