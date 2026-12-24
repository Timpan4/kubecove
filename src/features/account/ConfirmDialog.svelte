<script lang="ts">
	import type { Snippet } from "svelte";
	import { Button, Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/svelte";
	import type { ChangeReview } from "@/lib/account-text";

	let {
		review,
		destructive = true,
		pending,
		blocked = false,
		error,
		onCancel,
		onConfirm,
		children,
	}: {
		review: ChangeReview | null;
		destructive?: boolean;
		pending: boolean;
		blocked?: boolean;
		error: string | null;
		onCancel: () => void;
		onConfirm: () => void;
		children?: Snippet;
	} = $props();
</script>

<Dialog
	open={review !== null}
	onOpenChange={(open: boolean) => {
		if (!open && !pending) onCancel();
	}}
>
	<DialogContent class="max-w-md">
		<DialogHeader>
			<DialogTitle>{review?.title}</DialogTitle>
			<DialogDescription>{review?.message}</DialogDescription>
		</DialogHeader>
		{@render children?.()}
		{#if error}<p role="alert" class="text-sm text-destructive">{error}</p>{/if}
		<div class="flex justify-end gap-2">
			<Button type="button" variant="outline" disabled={pending} onclick={onCancel}>Cancel</Button>
			<Button type="button" variant={destructive ? "destructive" : "default"} disabled={pending || blocked} onclick={onConfirm}>
				{review?.confirm}
			</Button>
		</div>
	</DialogContent>
</Dialog>
