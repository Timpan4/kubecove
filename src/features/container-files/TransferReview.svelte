<script lang="ts">
	import { Alert, AlertDescription, AlertTitle, Button, Checkbox, Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle, Spinner } from "@/components/ui/svelte";
	import { confirmLabel, reviewFacts } from "./container-files-model";
	import type { TransferReviewView } from "./container-transfer-session";

	let { view, streams, onConfirm, onOverwrite, onClose }: {
		view: TransferReviewView;
		/** A download goes straight to the picked file. */
		streams: boolean;
		onConfirm: () => void;
		onOverwrite: (overwrite: boolean) => void;
		onClose: () => void;
	} = $props();

	const { review, status, direction } = $derived(view);
	const starting = $derived(status === "starting");
</script>

<Dialog open onOpenChange={(open: boolean) => { if (!open) onClose(); }}>
	<DialogContent class="max-h-[min(85vh,52rem)] max-w-xl overflow-y-auto" escapeKeydownBehavior={starting ? "ignore" : "close"} interactOutsideBehavior={starting ? "ignore" : "close"}>
		<DialogHeader>
			<DialogTitle class="wrap-anywhere">Review {direction} of {view.fileName}</DialogTitle>
			<DialogDescription class="wrap-anywhere">
				{review?.effect ?? (status === "failed" ? "This transfer could not be reviewed. Nothing was copied." : "Nothing is copied until you confirm.")}
			</DialogDescription>
		</DialogHeader>
		<p class="rounded-md border bg-background/50 p-3 font-mono text-xs wrap-anywhere">Context: {view.scope.target.clusterContext}</p>
		{#if status === "hashing" || (status === "checking" && !review)}
			<p role="status" class="flex items-center gap-2 text-xs text-muted-foreground"><Spinner />{status === "hashing" ? `Reading ${view.fileName}` : "Checking the container"}</p>
		{/if}
		{#if review}
			<dl class="min-w-0 rounded-md border bg-background/70 px-3 py-1.5 text-xs">
				{#each reviewFacts(review) as { label, value } (label)}
					<div class="grid grid-cols-[minmax(6rem,1fr)_minmax(0,3fr)] gap-2 border-b py-1.5 last:border-b-0">
						<dt class="text-muted-foreground">{label}</dt>
						<dd class="font-semibold wrap-anywhere">{value}</dd>
					</div>
				{/each}
			</dl>
			{#if review.warnings.length > 0}
				<ul aria-label="Warnings" class="flex flex-col gap-1 rounded-md border border-amber-500/35 bg-amber-500/5 p-3 text-xs">
					{#each review.warnings as warning (warning)}<li class="wrap-anywhere">{warning}</li>{/each}
				</ul>
			{/if}
			{#if direction === "download" && !streams}
				<p class="text-xs text-muted-foreground">This browser keeps the copy in its own storage until it is complete, then saves it as a download.</p>
			{/if}
			{#if review.existing}
				<label class="flex items-center gap-2 text-xs">
					<Checkbox checked={view.overwrite} disabled={status !== "ready"} onCheckedChange={onOverwrite} />
					Replace the existing file
				</label>
			{/if}
		{/if}
		{#if view.error}
			<Alert variant="destructive" class="border-destructive/30 bg-destructive/5">
				<AlertTitle class="wrap-anywhere">{view.fileName}</AlertTitle>
				<AlertDescription class="text-foreground/80 wrap-anywhere">{view.error}</AlertDescription>
			</Alert>
		{/if}
		<div class="flex flex-wrap justify-end gap-2">
			<Button type="button" variant="outline" disabled={starting} onclick={onClose}>Cancel</Button>
			{#if status !== "failed"}
				<Button type="button" variant={review?.existing ? "destructive" : "default"} disabled={status !== "ready" || !review?.reviewId} onclick={onConfirm}>{confirmLabel(direction, review)}</Button>
			{/if}
		</div>
	</DialogContent>
</Dialog>
