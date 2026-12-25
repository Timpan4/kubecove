<script lang="ts">
	import { createQuery } from "@tanstack/svelte-query";
	import FriendlyError from "@/components/FriendlyError.svelte";
	import { Badge, Button, Switch } from "@/components/ui/svelte";
	import type { ChipVariant } from "@/features/resource-detail/constants";
	import { zonedTimestamp } from "@/features/resource-detail/delivery-trace";
	import { compactToneBadgeClass, toneBadgeVariant } from "@/features/resource-detail/detailPresentation";
	import { sentence } from "@/features/resource-detail/resource-profile";
	import { finiteRead } from "@/lib/finite-read-lifecycle";
	import { disabledProfiles, setProfileEnabled } from "@/lib/profile-preferences";
	import type { ProfileReadState, ProfileSummary, ProfileSupport } from "@/lib/profile-types";
	import { queryKeys } from "@/lib/queryKeys";
	import { settingsStore } from "@/lib/settings-store";
	import { previewResourceProfile, type TauriClient } from "@/lib/tauri";
	import type { WorkspaceReadContext } from "@/lib/workspaceReadContext";

	let { client, profile, workspace }: {
		client: TauriClient;
		profile: ProfileSummary;
		workspace?: WorkspaceReadContext;
	} = $props();

	// `rust/gpui/src/inspector/settings_profiles.rs` uses the same words.
	const SUPPORT = {
		ready: ["Ready", "success"],
		partial: ["Partly readable", "warning"],
		notServed: ["No CRD", "neutral"],
		versionMismatch: ["Version not covered", "warning"],
		unknown: ["Not checked", "warning"],
	} satisfies Record<ProfileSupport, [string, ChipVariant]>;
	const READS = {
		allowed: ["Allowed", "success"],
		denied: ["Denied", "warning"],
		notServed: ["Not served", "neutral"],
		unknown: ["Not checked", "warning"],
	} satisfies Record<ProfileReadState, [string, ChipVariant]>;

	const context = $derived(workspace?.clusterContext ?? "");
	const namespaces = $derived([...(workspace?.namespaceScope ?? [])]);
	const source = $derived(workspace?.kubeconfigSourceKey);
	// Asks the cluster only when the user does, and forgets the answer with the page.
	const check = createQuery(() => ({
		...finiteRead({
			queryKey: queryKeys.resourceProfileCheck(context, profile.id, namespaces, source),
			label: "settings.profileCheck",
			read: (cancellable) => previewResourceProfile(client, context, profile.id, namespaces, source, cancellable),
		}),
		enabled: false,
		retry: false,
		gcTime: 0,
	}));
	const timezone = $derived($settingsStore.timestampTimezone);
</script>

{#snippet badge([label, tone]: [string, ChipVariant])}
	<Badge variant={toneBadgeVariant(tone)} class={`shrink-0 ${compactToneBadgeClass(tone)}`}>{label}</Badge>
{/snippet}

<div role="group" aria-label={profile.title} class="mt-3 flex flex-col gap-2 rounded-md border bg-background p-3 text-xs">
	<div class="flex items-center gap-3">
		<div class="min-w-0 flex-1">
			<div class="font-medium">{profile.title}</div>
			<div class="break-words font-mono text-muted-foreground">{profile.kind} in {profile.apiVersions.join(", ")}</div>
		</div>
		{#if workspace}
			<Button type="button" variant="outline" size="sm" aria-label={`Check ${profile.title}`}
				disabled={check.isFetching || !workspace.sourceReady} onclick={() => void check.refetch()}>
				{check.isFetching ? "Checking" : "Check"}
			</Button>
		{/if}
		<Switch
			checked={!$disabledProfiles.includes(profile.id)}
			onCheckedChange={(on) => setProfileEnabled(profile.id, on)}
			aria-label={profile.title}
		/>
	</div>
	{#if check.isError}
		<FriendlyError error={check.error} mode="compact" context={{ fallbackTitle: "The profile could not be checked" }} />
	{/if}
	{#if check.data}
		{@const { support, summary, servedVersions, reads, notes, cluster, checkedAt } = check.data}
		<div data-profile-support class="flex items-start gap-2">
			{@render badge(SUPPORT[support])}
			<p class="min-w-0 flex-1">{summary}</p>
		</div>
		{#if servedVersions.length > 0}
			<p class="text-muted-foreground">Served here: {servedVersions.join(", ")}</p>
		{/if}
		{#if reads.length > 0}
			<ul>
				{#each reads as { label, permission, state, message } (permission)}
					<li class="flex items-start gap-2 border-b py-1.5 last:border-b-0">
						<span class="w-36 shrink-0 text-muted-foreground">{label}</span>
						<div class="min-w-0 flex-1">
							<div class="break-words font-mono">{permission}</div>
							{#if message}<p class="break-words text-muted-foreground">{sentence(message)}</p>{/if}
						</div>
						{@render badge(READS[state])}
					</li>
				{/each}
			</ul>
		{/if}
		{#each notes as note (note)}
			<p class="text-muted-foreground">{note}</p>
		{/each}
		<p class="text-muted-foreground">Checked {cluster} {zonedTimestamp(checkedAt, timezone)}</p>
	{/if}
</div>
