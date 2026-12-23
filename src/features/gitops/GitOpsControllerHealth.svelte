<script lang="ts">
	import { ChevronDown, ChevronRight } from "lucide-svelte";
	import { createQuery } from "@tanstack/svelte-query";
	import FriendlyError from "@/components/FriendlyError.svelte";
	import { STATUS_BADGE_STYLES } from "@/components/status-badge-styles";
	import { formatExactTimestamp } from "@/components/timestamp-format";
	import { Badge, Button } from "@/components/ui/svelte";
	import { finiteRead } from "@/lib/finite-read-lifecycle";
	import { getGitOpsControllerHealth, type GitOpsControllerProvider } from "@/lib/gitops-controllers";
	import { queryKeys } from "@/lib/queryKeys";
	import { settingsStore } from "@/lib/settings-store";
	import type { TauriClient } from "@/lib/tauri";
	import type { ResourceSummary } from "@/lib/types";
	import {
		CONTROLLER_TONES,
		PROVIDER_TONES,
		controllerLabel,
		controllerReplicas,
		controllerResource,
		controllerRestarts,
		controllerState,
		controllerTransition,
		controllerVersion,
		gapSummary,
		instanceNotes,
		instanceTitle,
		providerDetail,
		providerName,
		providerNotes,
		providerStatus,
	} from "./controller-health";

	let {
		client,
		context,
		namespaces,
		kubeconfigSourceKey,
		enabled,
		providers,
		onResourceInspect,
	}: {
		client: TauriClient;
		context: string;
		namespaces: string[];
		kubeconfigSourceKey?: string;
		enabled: boolean;
		/** The providers the page shows. */
		providers: GitOpsControllerProvider[];
		onResourceInspect: (resource: ResourceSummary) => void;
	} = $props();

	const query = createQuery(() => ({
		...finiteRead({
			queryKey: queryKeys.gitOpsControllers(context, namespaces, kubeconfigSourceKey),
			label: "gitops.controllers",
			read: (request) => getGitOpsControllerHealth(client, context, namespaces, kubeconfigSourceKey, request),
		}),
		enabled,
		staleTime: 60_000,
	}));
	const shown = $derived((query.data?.providers ?? []).filter((health) => providers.includes(health.provider)));
	let open = $state<Partial<Record<GitOpsControllerProvider, boolean>>>({});
</script>

{#if query.isError}
	<FriendlyError
		mode="compact"
		error={query.error}
		context={{ operation: "resourcesLoad", fallbackTitle: "GitOps controller health could not load", partial: true }}
	/>
{/if}
{#each shown as health (health.provider)}
	{@const name = providerName(health)}
	{@const expanded = open[health.provider] === true}
	{@const tone = STATUS_BADGE_STYLES[PROVIDER_TONES[health.state]]}
	{@const gaps = gapSummary(health)}
	{@const detail = providerDetail(health)}
	<section class="@container rounded-lg border bg-surface-1 px-3 py-2.5 text-xs shadow-sm" aria-label={`${name} controller health`}>
		<div class="flex flex-wrap items-center gap-x-3 gap-y-1.5">
			<h2 class="font-heading text-sm font-semibold">{name} controllers</h2>
			<Badge variant={tone.variant} class={tone.className}>{providerStatus(health)}</Badge>
			{#if gaps}<span class="text-amber-700 dark:text-amber-300">{gaps}</span>{/if}
			<Button
				type="button"
				variant="ghost"
				size="sm"
				class="ml-auto"
				aria-expanded={expanded}
				aria-label={`${expanded ? "Hide" : "Show"} details for ${name} controllers`}
				onclick={() => (open[health.provider] = !expanded)}
			>
				{#if expanded}<ChevronDown data-icon="inline-start" />{:else}<ChevronRight data-icon="inline-start" />{/if}
				{expanded ? "Hide" : "Show"} details
			</Button>
		</div>
		{#if detail}<p class="mt-1 text-muted-foreground">{detail}</p>{/if}
		{#if expanded}
			{#each health.instances as instance (`${instance.namespace}/${instance.instance ?? ""}`)}
				<h3 class="mt-3 font-medium">{instanceTitle(instance)}</h3>
				<ul class="mt-1 divide-y rounded-md border">
					{#each instance.controllers as controller (`${controller.kind}/${controller.name}`)}
						{@const badge = STATUS_BADGE_STYLES[CONTROLLER_TONES[controller.state]]}
						{@const transition = controllerTransition(controller, formatExactTimestamp(controller.lastTransition, $settingsStore.timestampTimezone))}
						<li>
							<button
								type="button"
								class="grid w-full cursor-pointer grid-cols-2 items-center gap-x-3 gap-y-1 px-2.5 py-2 text-left hover:bg-accent/40 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring @min-[48rem]:grid-cols-[minmax(0,1.3fr)_9rem_minmax(0,1fr)_minmax(0,1.6fr)]"
								aria-label={controllerLabel(controller, transition)}
								onclick={() => onResourceInspect(controllerResource(controller, context))}
							>
								<span class="min-w-0">
									<span class="block truncate font-medium">{controller.component}</span>
									<span class="block truncate text-muted-foreground">{controller.kind} {controller.name}</span>
								</span>
								<span class="flex flex-wrap items-center gap-1.5">
									<Badge variant={badge.variant} class={badge.className}>{controllerState(controller)}</Badge>
									<span class="tabular-nums">{controllerReplicas(controller)}</span>
								</span>
								<span class="min-w-0 break-words">{controllerVersion(controller)}</span>
								<span class="min-w-0 break-words">
									<span class={controller.failing.length > 0 ? "block text-destructive" : "block"}>{controllerRestarts(controller)}</span>
									<span class="block text-muted-foreground">{transition}</span>
								</span>
							</button>
						</li>
					{/each}
				</ul>
				{#each instanceNotes(instance) as line}<p class="mt-1 text-muted-foreground">{line}</p>{/each}
			{/each}
			<div class="mt-3 space-y-1 border-t pt-2 text-muted-foreground">
				{#each providerNotes(health) as line}<p class="break-words">{line}</p>{/each}
			</div>
		{/if}
	</section>
{/each}
