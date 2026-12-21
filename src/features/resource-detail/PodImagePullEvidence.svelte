<script lang="ts">
	import { Badge } from "@/components/ui/svelte";
	import type { ImagePullEvidence } from "./pod-image-pull-evidence";
	import { compactToneBadgeClass, toneBadgeVariant } from "./detailPresentation";

	let { evidence }: { evidence: ImagePullEvidence[] } = $props();

	const CONTAINER_TITLES = {
		init: "Init container",
		container: "Container",
		ephemeral: "Ephemeral container",
	} as const;
</script>

{#if evidence.length > 0}
	<section class="flex flex-col gap-2" aria-label="Image pull evidence">
		<div class="text-xs font-semibold uppercase text-muted-foreground">Image pull evidence</div>
		{#each evidence as item, index (`${item.containerType}:${item.container}:${index}`)}
			<div class="flex flex-col gap-2 rounded-md border bg-background/80 p-3">
				<div class="flex flex-wrap items-center gap-2">
					<span class="text-xs font-semibold">
						{CONTAINER_TITLES[item.containerType]} · {item.container}
					</span>
					<Badge
						variant={toneBadgeVariant("error")}
						class={compactToneBadgeClass("error")}
					>
						{item.reason}
					</Badge>
				</div>
				<dl class="grid grid-cols-[7rem_minmax(0,1fr)] gap-x-3 gap-y-1 text-xs">
					<dt class="text-muted-foreground">Image</dt>
					<dd class="break-all font-mono">{item.image ?? "Not reported in Pod status"}</dd>
					<dt class="text-muted-foreground">Current state</dt>
					<dd>waiting - {item.reason}</dd>
					<dt class="text-muted-foreground">Kubelet message</dt>
					<dd class="break-all">{item.message ?? "Not reported in Pod status"}</dd>
					<dt class="text-muted-foreground">Previous state</dt>
					<dd>{item.previousState ?? "None reported"}</dd>
				</dl>
			</div>
		{/each}
		<p class="text-xs text-muted-foreground">
			Pod status reports an image pull failure. Check the Events tab for any related Failed or BackOff entries.
		</p>
	</section>
{/if}
