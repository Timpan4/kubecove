<script lang="ts">
	import { Button } from "@/components/ui/svelte";
	import { builtinTarget } from "@/features/resources/targetCatalog";
	import type { DeliveryObjectRef } from "@/lib/delivery-types";
	import type { LogTarget } from "@/lib/path-state";
	import type { ExactObjectOpener } from "./exactObjectOpener.svelte";
	import type { DiagnosisBlock, DiagnosisRow } from "./workload-diagnosis";
	import type { ResourceSummary } from "@/lib/types";

	let { block, opener, class: tone = "bg-background/70", onInspect }: {
		block: DiagnosisBlock;
		opener: ExactObjectOpener;
		class?: string;
		onInspect: (resource: ResourceSummary, logs?: LogTarget) => void;
	} = $props();

	function canOpen({ open }: DiagnosisRow): boolean {
		return Boolean(open?.apiVersion && builtinTarget({ kind: open.kind, apiVersion: open.apiVersion }));
	}

	function openLabel({ kind, name }: DeliveryObjectRef, logs: LogTarget | undefined): string {
		return logs ? `Open ${logs.previous ? "previous " : ""}logs of ${logs.container} in ${name}` : `Open ${kind} ${name}`;
	}

	function openRow({ open: target, logs }: DiagnosisRow) {
		if (target) void opener.open(target, (summary) => onInspect(summary, logs));
	}
</script>

<div role="group" aria-label={block.title} class={["rounded-md border p-3 text-xs", tone]}>
	<h3 class="font-semibold">{block.title}</h3>
	{#if block.note}<p class="mt-1 text-muted-foreground">{block.note}</p>{/if}
	<dl class="mt-1">
		{#each block.rows as row, index (index)}
			<div class="grid grid-cols-[7rem_minmax(0,1fr)] gap-2 border-b py-1.5 last:border-b-0">
				<dt class="break-words text-muted-foreground">{row.label}</dt>
				<dd class="flex items-start justify-between gap-2 font-semibold">
					<span class="min-w-0 break-words">{row.value}</span>
					{#if row.open && canOpen(row)}
						<Button variant="outline" size="xs" class="shrink-0" disabled={Boolean(opener.opening)}
							aria-label={openLabel(row.open, row.logs)}
							onclick={() => openRow(row)}>{row.logs ? row.logs.previous ? "Previous logs" : "Logs" : "Open"}</Button>
					{/if}
				</dd>
			</div>
		{/each}
	</dl>
</div>
