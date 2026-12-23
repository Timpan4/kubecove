<script lang="ts">
	import { Check, Copy } from "lucide-svelte";
	import { copyTextWithAnnouncement } from "@/components/copy-text";
	import { copyToast } from "@/components/CopyToast.svelte";
	import { Button } from "@/components/ui/svelte";
	import type { DeliveryCopy } from "./delivery-trace";

	// `CopyableText` for a value that the row shows in a short form.
	let { copy }: { copy: DeliveryCopy } = $props();

	let feedback = $state.raw({ value: "", copied: false, message: "" });
	// A refresh can put another value in this row, which was not copied.
	const current = $derived(feedback.value === copy.value ? feedback : null);

	async function copyFull() {
		const { label, value } = copy;
		const result = await copyTextWithAnnouncement((message) => (feedback = { value, copied: message.startsWith("Copied "), message }), navigator.clipboard, value, label);
		copyToast.set(result.startsWith("Copied ") ? `Copied ${label}: ${value}` : result);
	}
</script>

<Button type="button" variant="ghost" size="icon-sm" class="size-5 shrink-0" aria-label={`Copy ${copy.label}: ${copy.value}`} title={copy.value} onclick={copyFull}>
	{#if current?.copied}<Check class="size-3" />{:else}<Copy class="size-3" />{/if}
</Button>
<span class="sr-only" role="status" aria-live="polite">{current?.message ?? ""}</span>
