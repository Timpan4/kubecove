<script lang="ts">
	import { Square } from "lucide-svelte";
	import { Button, Spinner } from "@/components/ui/svelte";
	import { isRunning, transferStatus } from "./container-files-model";
	import type { TransferView } from "./container-transfer-session";

	let { transfer, onCancel, onReadAgain }: {
		transfer: TransferView;
		onCancel: () => void;
		/** Absent when the directory can no longer be read. */
		onReadAgain?: () => void;
	} = $props();

	const running = $derived(isRunning(transfer));
	const tone = $derived(
		transfer.state === "failed" ? "border-destructive/40 bg-destructive/10"
			: transfer.state === "unconfirmed" || (transfer.state === "completed" && !transfer.verified) ? "border-amber-500/35 bg-amber-500/5"
				: "bg-background/70",
	);
</script>

<section aria-label="Transfer" class={["flex min-w-0 flex-col gap-1.5 rounded-md border p-3", tone]}>
	<div class="flex flex-wrap items-center justify-between gap-2">
		<h4 class="min-w-0 font-semibold wrap-anywhere">{transfer.direction === "download" ? "Download" : "Upload"} of {transfer.path}</h4>
		{#if running}
			<Button type="button" variant="outline" size="xs" disabled={transfer.stopping} onclick={onCancel}><Square data-icon="inline-start" />Cancel transfer</Button>
		{/if}
	</div>
	<p class="text-muted-foreground wrap-anywhere">Container {transfer.scope.target.container}</p>
	<!-- Only the end is announced, not every percent. -->
	<div aria-live={running ? "off" : "polite"} class="flex flex-col gap-1">
		<p class="flex items-center gap-2 font-medium tabular-nums">{#if running}<Spinner class="size-3" />{/if}<span>{transferStatus(transfer)}</span></p>
		{#if transfer.detail}<p class="wrap-anywhere">{transfer.detail}</p>{/if}
		{#each transfer.warnings as warning (warning)}<p class="wrap-anywhere">{warning}</p>{/each}
	</div>
	{#if transfer.state === "unconfirmed" && onReadAgain}
		<div><Button type="button" variant="outline" size="xs" onclick={onReadAgain}>Read the directory again</Button></div>
	{/if}
</section>
