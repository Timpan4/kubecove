<script lang="ts">
	import { createQuery } from "@tanstack/svelte-query";
	import { tick } from "svelte";
	import FriendlyError from "@/components/FriendlyError.svelte";
	import {
		Button,
		Select,
		SelectContent,
		SelectGroup,
		SelectItem,
		SelectTrigger,
		SelectValue,
	} from "@/components/ui/svelte";
	import { loadingDelay } from "@/lib/loading-delay.svelte";
	import { queryKeys } from "@/lib/queryKeys";
	import { settingsStore } from "@/lib/settings-store";
	import { createTauriClient, listKubeContexts } from "@/lib/tauri";
	import type { ClusterContext } from "@/lib/types";

	let {
		value,
		onClusterChange,
	}: {
		value?: string;
		onClusterChange: (cluster: string) => void;
	} = $props();

	const client = createTauriClient();
	const kubeconfigSourceKey = $derived($settingsStore.kubeconfigSourceKey);
	const contextsQuery = createQuery<ClusterContext[]>(() => ({
		queryKey: queryKeys.kubeContexts(kubeconfigSourceKey),
		queryFn: () => listKubeContexts(client, kubeconfigSourceKey),
	}));

	const contexts = $derived(contextsQuery.data ?? []);
	const loading = loadingDelay(() => contextsQuery.isPending);
	const preferredContextName = $derived(
		contexts.find((context) => context.isCurrent)?.name ?? contexts[0]?.name ?? "",
	);
	const selectedValue = $derived(value ?? preferredContextName);
	let pickerValue = $derived(selectedValue);

	async function requestContext(cluster: string) {
		// Select commits locally before the session review. Round-trip its value so
		// Stay leaves the same option available for a second attempt.
		pickerValue = cluster;
		onClusterChange(cluster);
		await tick();
		pickerValue = selectedValue;
	}

	$effect(() => {
		if (!preferredContextName) return;
		if (!value) onClusterChange(preferredContextName);
	});
</script>

{#if loading.active}
	{#if loading.shown}
		<div class="flex items-center gap-2 text-xs text-muted-foreground">
			Loading contexts...
		</div>
	{/if}
{:else if contextsQuery.isError}
	<div class="flex flex-col gap-2">
		<FriendlyError
			error={contextsQuery.error}
			context={{ operation: "contextLoad", fallbackTitle: "Failed to load contexts" }}
		/>
		<Button type="button" variant="outline" size="sm" onclick={() => void contextsQuery.refetch()}>
			Retry
		</Button>
	</div>
{:else if contexts.length === 0}
	<div class="text-xs text-muted-foreground">No contexts found</div>
{:else}
	<div class="flex min-w-0 flex-row items-center gap-2">
		<span
			id="cluster-select-label"
			class="sr-only xl:not-sr-only xl:whitespace-nowrap xl:text-xs xl:font-bold xl:uppercase xl:tracking-wide xl:text-muted-foreground"
		>
			Cluster Context:
		</span>
		<Select value={pickerValue} onValueChange={requestContext}>
			<SelectTrigger
				id="cluster-select"
				aria-labelledby="cluster-select-label"
				title={selectedValue}
				class="h-8 min-w-0 max-w-full bg-background/50 text-xs"
			>
				<SelectValue placeholder="Select a context..." />
			</SelectTrigger>
			<SelectContent>
				<SelectGroup>
					{#each contexts as context (context.name)}
						<SelectItem value={context.name}>{context.name}</SelectItem>
					{/each}
				</SelectGroup>
			</SelectContent>
		</Select>
	</div>
{/if}
