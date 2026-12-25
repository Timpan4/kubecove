<script lang="ts">
	import { createQuery } from "@tanstack/svelte-query";
	import FriendlyError from "@/components/FriendlyError.svelte";
	import { queryKeys } from "@/lib/queryKeys";
	import { createTauriClient, listResourceProfiles } from "@/lib/tauri";
	import type { WorkspaceReadContext } from "@/lib/workspaceReadContext";
	import ProfileSettingsEntry from "./ProfileSettingsEntry.svelte";

	let { title, description, workspace }: {
		title: string;
		description: string;
		/** The open workspace, whose context a check asks. */
		workspace?: WorkspaceReadContext;
	} = $props();

	const MAX_NAMED = 3;
	const client = createTauriClient();
	const catalog = createQuery(() => ({
		queryKey: queryKeys.resourceProfiles,
		queryFn: () => listResourceProfiles(client),
		staleTime: Number.POSITIVE_INFINITY,
	}));
	// Says which context a check asks before the user starts one.
	const scope = $derived.by(() => {
		if (!workspace) return "Open a workspace to check a profile against its context.";
		const { clusterContext, namespaceScope: names } = workspace;
		if (names.length === 0) return `Checks use ${clusterContext}, all namespaces.`;
		if (names.length > MAX_NAMED) return `Checks use ${clusterContext}, ${names.length} namespaces.`;
		return `Checks use ${clusterContext}, ${names.length === 1 ? "namespace" : "namespaces"} ${names.join(", ")}.`;
	});
</script>

<section aria-label={title} class="rounded-md border bg-card p-3">
	<div class="flex flex-col gap-1">
		<h3 class="text-sm font-medium">{title}</h3>
		<p class="text-xs text-muted-foreground">{description}</p>
		<p class="text-xs text-muted-foreground">{scope}</p>
	</div>
	{#if catalog.isError}
		<div class="mt-3">
			<FriendlyError error={catalog.error} mode="compact" context={{ fallbackTitle: "Resource profiles failed to load" }} />
		</div>
	{/if}
	{#each catalog.data ?? [] as profile (profile.id)}
		<ProfileSettingsEntry {client} {profile} {workspace} />
	{/each}
</section>
