<script lang="ts">
	import { createQuery } from "@tanstack/svelte-query";
	import { ExternalLink, RefreshCw } from "lucide-svelte";
	import FriendlyError from "@/components/FriendlyError.svelte";
	import { Badge, Button } from "@/components/ui/svelte";
	import { finiteRead } from "@/lib/finite-read-lifecycle";
	import type { ProfileTarget } from "@/lib/profile-types";
	import { queryKeys } from "@/lib/queryKeys";
	import { settingsStore } from "@/lib/settings-store";
	import { getResourceProfile, type TauriClient } from "@/lib/tauri";
	import type { ResourceSummary } from "@/lib/types";
	import { zonedTimestamp } from "./delivery-trace";
	import { compactToneBadgeClass, toneBadgeVariant } from "./detailPresentation";
	import { profileRows } from "./resource-profile";

	let {
		client,
		resource,
		target,
		kubeconfigSourceKey,
		onInspect,
	}: {
		client: TauriClient;
		resource: ResourceSummary;
		target: ProfileTarget;
		kubeconfigSourceKey?: string;
		onInspect: (resource: ResourceSummary) => void;
	} = $props();

	const query = createQuery(() => ({
		...finiteRead({
			queryKey: queryKeys.resourceProfile(resource, kubeconfigSourceKey, target.uid, target.disabled),
			label: "detail.profile",
			read: (cancellable) => getResourceProfile(client, resource.cluster, target, kubeconfigSourceKey, cancellable),
		}),
		retry: false,
		staleTime: 30_000,
	}));
	const profile = $derived(query.data);
	const timezone = $derived($settingsStore.timestampTimezone);
	const rows = $derived(profile ? profileRows(profile, timezone) : []);
	const title = $derived(profile?.title ?? (resource.dynamic ? "Profile" : "Related objects"));
</script>

<!-- Most kinds have no profile, so nothing shows until there is something to say. -->
{#if profile || query.isError}
	<section aria-label={title} data-resource-profile class="@container mb-3 flex min-w-0 flex-col gap-3 rounded-md border bg-background/70 p-3 text-xs">
		<div class="flex min-h-7 flex-wrap items-center gap-2">
			<h3 class="font-semibold uppercase text-muted-foreground">{title}</h3>
			<Button type="button" variant="ghost" size="icon-sm" class="ml-auto" aria-label={`Refresh ${title}`}
				disabled={query.isFetching} onclick={() => void query.refetch()}>
				<RefreshCw />
			</Button>
		</div>
		{#if query.isError}
			<FriendlyError
				error={query.error}
				mode={profile ? "compact" : "full"}
				context={{ operation: "detailsLoad", fallbackTitle: `Failed to ${profile ? "refresh" : "load"} ${title}` }}
			/>
		{/if}
		{#if profile}
			{#if profile.fallback}<p class="break-words">{profile.fallback}</p>{/if}
			{#if rows.length > 0}
				<dl>
					{#each rows as row, index (index)}
						<div class="grid gap-x-2 border-b py-1.5 last:border-b-0 @xs:grid-cols-[7rem_minmax(0,1fr)]">
							<dt class="break-words text-muted-foreground">{row.label}</dt>
							<dd class="min-w-0">
								<div class={`flex items-start gap-1 ${row.value ? "" : "flex-wrap"}`}>
									{#if row.value}<span class="min-w-0 wrap-anywhere font-mono font-semibold">{row.value}</span>{/if}
									{#each row.badges as badge, index (index)}
										<Badge variant={toneBadgeVariant(badge.tone)} class={`shrink-0 ${compactToneBadgeClass(badge.tone)}`}>{badge.label}</Badge>
									{/each}
									{#if row.open}
										{@const { label, resource: linked } = row.open}
										<Button type="button" variant="ghost" size="icon-sm" class="shrink-0" aria-label={label} title={label} onclick={() => onInspect(linked)}>
											<ExternalLink />
										</Button>
									{/if}
								</div>
								{#if row.note}<p class="break-words text-muted-foreground">{row.note}</p>{/if}
							</dd>
						</div>
					{/each}
				</dl>
			{/if}
			{#each profile.notes as note, index (index)}
				<p class="break-words text-muted-foreground">{note}</p>
			{/each}
			<p class="text-muted-foreground">Read {zonedTimestamp(profile.readAt, timezone)}</p>
		{/if}
	</section>
{/if}
