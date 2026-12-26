<script lang="ts">
	import { createQuery } from "@tanstack/svelte-query";
	import { Badge, Button } from "@/components/ui/svelte";
	import { messageFromError } from "@/lib/error-redaction";
	import type { ExternalProviderProfile } from "@/lib/external-metrics-types";
	import { finiteRead } from "@/lib/finite-read-lifecycle";
	import { queryKeys } from "@/lib/queryKeys";
	import { checkExternalProvider, type TauriClient } from "@/lib/tauri";
	import { endpointText, PROVIDER_KINDS, PROVIDER_STATES } from "./provider-form";

	let { client, provider, kubeconfigEnvVar, busy, onRemove }: {
		client: TauriClient;
		provider: ExternalProviderProfile;
		kubeconfigEnvVar?: string;
		busy: boolean;
		onRemove: () => void;
	} = $props();

	// Only the button starts a check. Closing the list cancels it.
	const check = createQuery(() => ({
		...finiteRead({
			queryKey: queryKeys.externalProviderCheck(provider.clusterContext, provider.id, kubeconfigEnvVar),
			label: "external-provider.check",
			read: (cancellable) => checkExternalProvider(client, { providerId: provider.id, clusterContext: provider.clusterContext, kubeconfigEnvVar }, cancellable),
		}),
		enabled: false,
		retry: false,
		gcTime: 0,
	}));
	const labels = $derived(Object.entries(provider.clusterLabels).map(([name, value]) => `${name}=${value}`).join(", "));
</script>

<div role="group" aria-label={provider.name} class="flex min-w-0 flex-col gap-2 rounded-md border p-2 text-xs">
	<div class="flex flex-wrap items-start justify-between gap-2">
		<div class="flex min-w-0 flex-1 basis-56 flex-col gap-0.5">
			<div class="flex flex-wrap items-center gap-2">
				<span class="font-medium [overflow-wrap:anywhere]">{provider.name}</span>
				<Badge variant="outline">{PROVIDER_KINDS[provider.kind]}</Badge>
			</div>
			<span class="font-mono text-muted-foreground [overflow-wrap:anywhere]">{endpointText(provider.endpoint)}</span>
			{#if labels}<span class="text-muted-foreground [overflow-wrap:anywhere]">Cluster labels: {labels}</span>{/if}
			{#if provider.managed}<span class="text-muted-foreground">Set by the server operator</span>
			{:else if provider.credentialStored}<span class="text-muted-foreground">Credential stored</span>{/if}
		</div>
		<div class="flex gap-1">
			<Button variant="outline" size="xs" disabled={check.isFetching} aria-label={`Check ${provider.name}`} onclick={() => void check.refetch()}>{check.isFetching ? "Checking…" : "Check"}</Button>
			{#if !provider.managed}<Button variant="ghost" size="xs" disabled={busy} aria-label={`Remove ${provider.name}`} onclick={onRemove}>Remove</Button>{/if}
		</div>
	</div>
	<div role="status">
		{#if check.isError && !check.isFetching}
			<p class="text-destructive">{messageFromError(check.error)}</p>
		{:else if check.data && !check.isFetching}
			<p class="flex flex-wrap gap-x-2">
				<span class={["font-medium", check.data.state !== "reachable" && "text-amber-600 dark:text-amber-400"]}>{PROVIDER_STATES[check.data.state]}</span>
				<span class="text-muted-foreground">{check.data.message}</span>
				{#if check.data.version}<span class="text-muted-foreground">Version {check.data.version}</span>{/if}
			</p>
		{/if}
	</div>
</div>
