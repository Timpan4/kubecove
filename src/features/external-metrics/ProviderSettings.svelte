<script lang="ts">
	import { createQuery, useQueryClient } from "@tanstack/svelte-query";
	import { Plus } from "lucide-svelte";
	import { Button } from "@/components/ui/svelte";
	import { messageFromError } from "@/lib/error-redaction";
	import type { ExternalProviderProfile } from "@/lib/external-metrics-types";
	import { loadingDelay } from "@/lib/loading-delay.svelte";
	import { queryKeys } from "@/lib/queryKeys";
	import { listExternalProviders, removeExternalProvider, saveExternalProvider, type TauriClient } from "@/lib/tauri";
	import Choice from "./Choice.svelte";
	import { emptyProviderForm, parseProviderForm } from "./provider-form";
	import ProviderFormFields from "./ProviderFormFields.svelte";
	import ProviderRow from "./ProviderRow.svelte";
	import ReadError from "./ReadError.svelte";

	let { client, context, contexts, kubeconfigEnvVar, ready }: {
		client: TauriClient;
		/** The workspace's primary context. Null when Settings opens without a workspace. */
		context: string | null;
		/** Every workspace context. A provider belongs to exactly one. */
		contexts: readonly string[];
		kubeconfigEnvVar?: string;
		ready: boolean;
	} = $props();

	const queryClient = useQueryClient();
	let chosen = $state<string | null>(null);
	const shownContext = $derived(contexts.find((name) => name === chosen) ?? context);
	const queryKey = $derived(queryKeys.externalProviders(shownContext ?? "", kubeconfigEnvVar));
	const query = createQuery(() => ({
		queryKey,
		queryFn: () => listExternalProviders(client, { clusterContext: shownContext ?? "", kubeconfigEnvVar }),
		enabled: ready && shownContext !== null,
		retry: false,
	}));
	const loading = loadingDelay(() => query.isLoading);

	let adding = $state(false);
	let form = $state(emptyProviderForm());
	let busy = $state(false);
	let failure = $state<string | null>(null);

	function closeForm() {
		adding = false;
		form = emptyProviderForm();
		failure = null;
	}
	function chooseContext(name: string) {
		// A half-written provider was meant for the other context.
		closeForm();
		chosen = name;
	}

	async function run<Result>(task: () => Promise<Result>): Promise<boolean> {
		busy = true;
		failure = null;
		const changed = queryKey;
		try {
			await task();
			return true;
		} catch (caught) {
			failure = messageFromError(caught);
			return false;
		} finally {
			busy = false;
			await queryClient.invalidateQueries({ queryKey: changed });
		}
	}

	async function save() {
		if (busy || shownContext === null) return;
		const { value, error } = parseProviderForm(form);
		if (!value) {
			failure = error;
			return;
		}
		const request = { ...value, clusterContext: shownContext, kubeconfigEnvVar, ...(value.auth !== "none" && { secret: form.secret }) };
		// The secret leaves the page when it is sent, whatever the answer is.
		form.secret = "";
		if (await run(() => saveExternalProvider(client, request)) && shownContext === request.clusterContext) closeForm();
	}

	const remove = (provider: ExternalProviderProfile) =>
		run(() => removeExternalProvider(client, { providerId: provider.id, clusterContext: provider.clusterContext, kubeconfigEnvVar }));
</script>

{#if shownContext === null}
	<p class="rounded-md border bg-card p-4 text-sm text-muted-foreground">Open a workspace to see its external providers.</p>
{:else}
	<div class="flex min-w-0 flex-col gap-3 text-xs">
		{#if contexts.length > 1}
			<div class="flex items-center gap-2">
				<span class="text-muted-foreground" aria-hidden="true">Context</span>
				<Choice label="Context" value={shownContext} options={contexts.map((name) => ({ value: name, label: name }))} onChange={chooseContext} />
			</div>
		{/if}
		{#if query.isError}
			<ReadError title="Metrics providers could not be read" error={query.error} retrying={query.isFetching} onRetry={() => void query.refetch()} />
		{:else if query.data}
			{#each query.data.providers as provider (provider.id)}
				<ProviderRow {client} {provider} {kubeconfigEnvVar} {busy} onRemove={() => void remove(provider)} />
			{:else}
				<p class="text-muted-foreground">No provider is registered for this context.</p>
			{/each}
			{#if adding}
				<ProviderFormFields bind:form context={shownContext} urlAllowed={query.data.urlAllowed} saving={busy} {failure} onSave={() => void save()} onCancel={closeForm} />
			{:else}
				{#if failure}<p role="alert" class="text-destructive [overflow-wrap:anywhere]">{failure}</p>{/if}
				<Button class="self-start" variant="outline" size="sm" onclick={() => { failure = null; adding = true; }}><Plus data-icon="inline-start" />Add provider</Button>
			{/if}
		{:else if loading.shown}
			<p role="status" class="text-muted-foreground">Loading providers…</p>
		{/if}
	</div>
{/if}
