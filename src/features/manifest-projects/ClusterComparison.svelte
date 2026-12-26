<script lang="ts">
	import { X } from "lucide-svelte";
	import AreaSection from "@/components/AreaSection.svelte";
	import FriendlyError from "@/components/FriendlyError.svelte";
	import { STATUS_BADGE_STYLES } from "@/components/status-badge-styles";
	import { Badge, Button, Spinner } from "@/components/ui/svelte";
	import type { ManifestLiveComparison } from "@/lib/manifest-projects-types";
	import type { PlanObjectRef } from "@/lib/plans-types";
	import type { LatestRead } from "./latest-read.svelte";
	import { comparisonVerdict, objectName, PART_TITLES, PART_TONES, partValue } from "./manifest-model";
	import OriginLink from "./OriginLink.svelte";

	let { object, context, read, onAgain, onClose }: {
		object: PlanObjectRef;
		context: string;
		read: LatestRead<ManifestLiveComparison>;
		onAgain: () => void;
		onClose: () => void;
	} = $props();

	const PARTS = [
		{ key: "local", title: "Local", note: "What this project renders." },
		{ key: "admission", title: "Admission", note: "The API server's answer to a dry run. A later apply can still be refused." },
		{ key: "live", title: "Live", note: "The object in the cluster now." },
	] as const;
	let root: HTMLDivElement;
	$effect(() => {
		// The object row that was pressed can be far above.
		if (object) root.scrollIntoView({ block: "nearest" });
	});
</script>

<div bind:this={root}>
	<AreaSection title="Cluster comparison">
		<div class="flex flex-wrap items-center gap-2">
			<span class="font-medium wrap-anywhere">{objectName(object)}</span>
			<span class="min-w-0 flex-1 text-muted-foreground wrap-anywhere">in {context}</span>
			<Button type="button" variant="outline" size="sm" disabled={read.pending} onclick={onAgain}>Compare again</Button>
			<Button type="button" variant="ghost" size="icon-sm" aria-label="Close cluster comparison" onclick={onClose}><X /></Button>
		</div>
		{#if read.pending}
			<p role="status" class="flex items-center gap-2 text-muted-foreground"><Spinner />Sending a dry run and reading the live object. Nothing changes.</p>
		{:else if read.error}
			<FriendlyError error={read.error} mode="compact" context={{ fallbackTitle: "Could not compare with the cluster" }} />
		{:else if read.value}
			{@const result = read.value}
			<div class="grid gap-3 @min-[48rem]:grid-cols-3">
				{#each PARTS as { key, title, note } (key)}
					{@const part = result[key]}
					{@const badge = STATUS_BADGE_STYLES[PART_TONES[part.state]]}
					<div role="group" aria-label={title} data-part-state={part.state} class="flex min-w-0 flex-col gap-1.5 rounded-md border p-2">
						<div class="flex flex-wrap items-center gap-2"><h4 class="font-semibold">{title}</h4><Badge variant={badge.variant} class={badge.className}>{PART_TITLES[part.state]}</Badge></div>
						{#if part.state === "available"}
							<p class="text-muted-foreground">{note}</p>
							{#if key === "local"}<OriginLink origin={result.origin} />{/if}
							<!-- svelte-ignore a11y_no_noninteractive_tabindex -- A long manifest scrolls, so the keyboard has to reach it. -->
							<pre tabindex="0" class="max-h-[40vh] overflow-auto rounded-md border bg-muted/15 p-2 font-mono leading-5" aria-label={`${title} YAML`}>{part.yaml ?? ""}</pre>
						{:else}
							<p class="wrap-anywhere">{part.reason ?? "KubeCove did not get a reason."}</p>
						{/if}
					</div>
				{/each}
			</div>
			<p role="status" class="font-medium">{comparisonVerdict(result)}</p>
			{#if result.fields.length}
				<ul class="flex flex-col divide-y" aria-label="Different fields">
					{#each result.fields as field (field.path)}
						<li class="flex min-w-0 flex-col gap-1 py-1.5" aria-label={field.path}>
							<span class="font-mono wrap-anywhere">{field.path}</span>
							<dl class="grid gap-x-3 gap-y-0.5 @min-[48rem]:grid-cols-3">
								{#each PARTS as { key, title } (key)}
									<div class="min-w-0 wrap-anywhere"><dt class="inline text-muted-foreground">{title}:</dt> <dd class="inline font-mono">{partValue(result[key], field[key])}</dd></div>
								{/each}
							</dl>
						</li>
					{/each}
				</ul>
			{/if}
		{/if}
	</AreaSection>
</div>
