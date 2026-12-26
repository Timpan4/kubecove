<script lang="ts">
	import { Button, Spinner } from "@/components/ui/svelte";
	import type { DeliveryProvider } from "@/lib/delivery-types";
	import { messageFromError } from "@/lib/error-redaction";
	import type { DefinitionTemplate } from "@/lib/gitops-definitions-types";
	import { loadingDelay } from "@/lib/loading-delay.svelte";
	import type { TauriClient } from "@/lib/tauri";
	import { listGitopsDefinitionTemplates } from "@/lib/tauri-gitops-definitions";
	import { PROVIDER_LABELS } from "./definition-model";

	let { client, provider, disabled = false, onPick }: {
		client: TauriClient;
		/** Only this provider's templates. Without it both are shown. */
		provider?: DeliveryProvider;
		disabled?: boolean;
		onPick: (template: DefinitionTemplate) => void;
	} = $props();

	let templates = $state.raw<DefinitionTemplate[] | null>(null);
	let error = $state<string | null>(null);
	let attempt = $state(0);
	$effect(() => {
		void attempt;
		let current = true;
		error = null;
		listGitopsDefinitionTemplates(client).then(
			(answer) => { if (current) templates = answer; },
			(cause) => { if (current) error = messageFromError(cause); },
		);
		return () => { current = false; };
	});
	const loading = loadingDelay(() => templates === null && error === null);
	const groups = $derived((provider ? [provider] : (["argo", "flux"] as const))
		.map((name) => ({ name, items: (templates ?? []).filter((template) => template.provider === name) }))
		.filter(({ items }) => items.length > 0));
</script>

{#if error}
	<div role="alert" class="flex flex-wrap items-center justify-between gap-2 rounded-md border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive">
		<span class="min-w-0 wrap-anywhere">The templates could not be read. {error}</span>
		<Button type="button" variant="outline" size="sm" onclick={() => (attempt += 1)}>Retry</Button>
	</div>
{:else if loading.shown}
	<p class="flex items-center gap-2 text-xs text-muted-foreground"><Spinner />Reading templates</p>
{:else}
	<div class="flex flex-col gap-3">
		{#each groups as { name, items } (name)}
			<div role="group" aria-label={`${PROVIDER_LABELS[name]} templates`} class="flex flex-col gap-2">
				<h3 class="text-xs font-semibold text-muted-foreground">{PROVIDER_LABELS[name]}</h3>
				<div class="flex flex-wrap gap-2">
					{#each items as template (template.id)}<Button type="button" variant="outline" size="sm" {disabled} onclick={() => onPick(template)}>{template.label}</Button>{/each}
				</div>
			</div>
		{/each}
	</div>
{/if}
