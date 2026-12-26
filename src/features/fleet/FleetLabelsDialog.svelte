<script lang="ts">
	import { Button, Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle, Input } from "@/components/ui/svelte";
	import { FLEET_LABEL_LENGTH } from "@/lib/fleet-labels";
	import type { FleetContextLabels } from "@/lib/fleet-types";

	let { context, labels, onSave, onClose }: {
		context: string;
		labels: FleetContextLabels;
		/** Throws when the labels cannot be stored. */
		onSave: (labels: FleetContextLabels) => void;
		onClose: () => void;
	} = $props();

	const base = $props.id();
	const initial = () => ({ environment: labels.environment ?? "", team: labels.team ?? "" });
	let draft = $state(initial());
	let failed = $state(false);

	function save(event: SubmitEvent) {
		event.preventDefault();
		try {
			onSave(draft);
		} catch {
			failed = true;
			return;
		}
		onClose();
	}
</script>

<Dialog open onOpenChange={(open: boolean) => { if (!open) onClose(); }}>
	<DialogContent>
		<DialogHeader>
			<DialogTitle class="wrap-anywhere">Labels of {context}</DialogTitle>
			<DialogDescription>Labels group contexts on this page. They are kept in this browser and change nothing in the cluster.</DialogDescription>
		</DialogHeader>
		<form class="flex flex-col gap-3 text-xs" onsubmit={save}>
			<div class="grid gap-1">
				<label for={`${base}-environment`} class="font-medium">Environment</label>
				<Input id={`${base}-environment`} maxlength={FLEET_LABEL_LENGTH} autocomplete="off" bind:value={draft.environment} />
			</div>
			<div class="grid gap-1">
				<label for={`${base}-team`} class="font-medium">Team</label>
				<Input id={`${base}-team`} maxlength={FLEET_LABEL_LENGTH} autocomplete="off" bind:value={draft.team} />
			</div>
			{#if failed}<p role="alert" class="text-destructive">The labels could not be saved in this browser.</p>{/if}
			<div class="flex flex-wrap justify-end gap-2">
				<Button type="button" variant="outline" onclick={onClose}>Cancel</Button>
				<Button type="submit">Save labels</Button>
			</div>
		</form>
	</DialogContent>
</Dialog>
