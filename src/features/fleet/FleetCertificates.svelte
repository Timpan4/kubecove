<script lang="ts">
	import { Button, Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/svelte";
	import type { DeliveryObjectRef } from "@/lib/delivery-types";
	import { certificateNotes, certificateRows, contextCount, type FleetContextRead, omittedCount } from "./fleet-model";
	import FleetRows from "./FleetRows.svelte";
	import FleetSection from "./FleetSection.svelte";

	let { reads, unasked, ready, onReadTlsSecrets, onOpen }: {
		/** The contexts that are shown. */
		reads: readonly FleetContextRead[];
		/** The shown contexts whose TLS Secrets the user has not asked for. */
		unasked: readonly string[];
		ready: boolean;
		/** The user confirmed the read for these contexts. */
		onReadTlsSecrets: (contexts: readonly string[]) => void;
		onOpen: (object: DeliveryObjectRef) => void;
	} = $props();

	/** The contexts the open question names. Only these are read, whatever the page shows by then. */
	let asking = $state.raw<readonly string[] | null>(null);
	const rows = $derived(certificateRows(reads));
	const omitted = $derived(omittedCount(reads, "certificatesOmitted"));

	function confirm() {
		if (asking) onReadTlsSecrets(asking);
		asking = null;
	}
</script>

<FleetSection name="Certificates" notes={certificateNotes(reads)}>
	{#snippet actions()}
		{#if unasked.length > 0}
			<Button type="button" variant="outline" size="sm" disabled={!ready} onclick={() => (asking = unasked)}>Read TLS Secrets</Button>
		{/if}
	{/snippet}
	{#if rows.length > 0}
		<FleetRows {rows} {onOpen} />
	{:else}
		<p class="text-muted-foreground">No certificate in what was read.</p>
	{/if}
	{#if omitted > 0}<p class="text-muted-foreground">{omitted} more are not listed.</p>{/if}
</FleetSection>

{#if asking}
	<Dialog open onOpenChange={(open: boolean) => { if (!open) asking = null; }}>
		<DialogContent>
			<DialogHeader>
				<DialogTitle>Read TLS Secrets?</DialogTitle>
				<DialogDescription>KubeCove lists the TLS Secrets of {contextCount(asking.length)} and shows only when their certificates end. Kubernetes sends whole Secrets to the KubeCove backend, including private keys, and can record the read in its audit log.</DialogDescription>
			</DialogHeader>
			<ul aria-label="Contexts to read" class="max-h-40 list-disc overflow-y-auto pl-4 text-xs">
				{#each asking as context (context)}<li class="wrap-anywhere">{context}</li>{/each}
			</ul>
			<p class="text-xs text-muted-foreground">Refresh fleet reads them again until you leave this page.</p>
			<div class="flex flex-wrap justify-end gap-2">
				<Button type="button" variant="outline" onclick={() => (asking = null)}>Cancel</Button>
				<Button type="button" onclick={confirm}>Read TLS Secrets</Button>
			</div>
		</DialogContent>
	</Dialog>
{/if}
