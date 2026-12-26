<script lang="ts">
	import { createQuery } from "@tanstack/svelte-query";
	import AreaSection from "@/components/AreaSection.svelte";
	import { Button, Spinner } from "@/components/ui/svelte";
	import {
		ACCESS_LIMIT,
		type AccessEvidenceItem,
		bindingEvidence,
		decisionLabel,
		operationText,
		roleEvidence,
	} from "@/features/rbac/access-explanation";
	import type { AreaConnection } from "@/lib/area-props";
	import { messageFromError } from "@/lib/error-redaction";
	import { finiteRead } from "@/lib/finite-read-lifecycle";
	import { loadingDelay } from "@/lib/loading-delay.svelte";
	import { queryKeys } from "@/lib/queryKeys";
	import { settingsStore } from "@/lib/settings-store";
	import { getAccessExplanation } from "@/lib/tauri";
	import { formatExactTimestamp } from "@/components/timestamp-format";
	import type { RbacAccessReviewIdentity, RbacAccessReviewTarget } from "@/lib/types";

	const NO_TARGET: RbacAccessReviewTarget = { kind: "nonResource", verb: "", nonResourceUrl: "" };
	const COLORS = {
		Allowed: "text-emerald-600 dark:text-emerald-300",
		Denied: "text-destructive",
		"Not allowed": "text-amber-600 dark:text-amber-300",
		"Not decided": "text-amber-600 dark:text-amber-300",
	} satisfies Record<ReturnType<typeof decisionLabel>, string>;

	let { client, context, kubeconfigEnvVar, target, identity, immediate = false }: AreaConnection & {
		/** The denied or checked action. Null while the RBAC form is incomplete. */
		target: RbacAccessReviewTarget | null;
		/** The identity in the RBAC form. The explanation is always about the workspace's own one. */
		identity?: RbacAccessReviewIdentity;
		/** The user already asked for this action, so read without a second button. */
		immediate?: boolean;
	} = $props();

	const operation = $derived(JSON.stringify([context, kubeconfigEnvVar, target]));
	// The RBAC form changes the action while the user types, so an answer belongs to the action it was asked for.
	let askedFor = $state("");
	const asked = $derived(target !== null && (immediate || askedFor === operation));
	const query = createQuery(() => {
		const wanted = target ?? NO_TARGET;
		return {
			...finiteRead({
				queryKey: queryKeys.accessExplanation(context, wanted, kubeconfigEnvVar),
				label: "access.explanation",
				read: (cancellable) => getAccessExplanation(client, { clusterContext: context, target: wanted, kubeconfigEnvVar }, cancellable),
			}),
			enabled: asked,
			retry: false,
			// Every opening asks for a new decision.
			gcTime: 0,
			staleTime: Number.POSITIVE_INFINITY,
		};
	});
	const loading = loadingDelay(() => asked && query.isPending);
	const explanation = $derived(asked && !loading.active ? query.data : undefined);
	const decision = $derived(explanation && decisionLabel(explanation));
	const otherIdentity = $derived(identity && !(identity.kind === "user" && identity.username === explanation?.identity?.username));
	const time = (timestamp: string) => formatExactTimestamp(timestamp, $settingsStore.timestampTimezone, "millisecond") ?? timestamp;

	function read() {
		if (asked && query.isFetching) return;
		if (asked) void query.refetch();
		else askedFor = operation;
	}
</script>

{#snippet evidence(heading: string, items: AccessEvidenceItem[], omitted: number)}
	{#if items.length > 0}
		<div class="flex flex-col gap-2">
			<h4 class="font-semibold">{heading}</h4>
			{#each items as item (item.title)}
				<div role="group" aria-label={item.title} class="rounded-md border bg-background/40 p-2">
					<div class="flex flex-wrap items-baseline justify-between gap-x-2">
						<span class="min-w-0 break-words font-semibold">{item.title}</span>
						<span class="text-muted-foreground">{item.label}</span>
					</div>
					<ul class="mt-1 flex flex-col gap-0.5">
						{#each item.lines as line, index (index)}<li class="break-words">{line}</li>{/each}
					</ul>
				</div>
			{/each}
			{#if omitted > 0}<p class="text-muted-foreground">{omitted} more not shown</p>{/if}
		</div>
	{/if}
{/snippet}

<!-- An alert around it would color every line as an error and add space below each paragraph. -->
<div class="min-w-0 text-foreground [&_p]:mb-0!">
	<AreaSection title="Access explanation">
		{#if !target}
			<p class="text-muted-foreground">Choose an action to explain.</p>
		{:else}
			{#if otherIdentity}
				<p class="text-muted-foreground">This explains the account you are signed in as. Verify access checks the identity in the form.</p>
			{/if}
			{#if explanation && decision}
				<div class="flex flex-col gap-1">
					<p class={["text-sm font-semibold", COLORS[decision]]}>{query.isError ? `Previous decision: ${decision}` : decision}</p>
					<p class="break-words font-mono">{operationText(explanation.target)}</p>
					<p class="break-words">{query.isError ? "The last check failed. Current access is unknown." : explanation.summary}</p>
					{#if explanation.decision?.reason}<p class="break-words text-muted-foreground">{explanation.decision.reason}</p>{/if}
					{#if explanation.decision?.evaluationError}<p class="break-words text-destructive">{explanation.decision.evaluationError}</p>{/if}
				</div>
				<div class="text-muted-foreground">
					{#if explanation.identity}
						<p class="break-words">Signed in as {explanation.identity.username}</p>
						{#if explanation.identity.groups.length > 0}<p class="break-words">Groups: {explanation.identity.groups.join(", ")}</p>{/if}
					{:else}
						<p>Kubernetes did not say who you are signed in as.</p>
					{/if}
				</div>
				{@render evidence("Bindings that name you", explanation.bindings.map(bindingEvidence), explanation.omittedBindings)}
				{@render evidence("Roles that match, without an observed binding to you here", explanation.unboundRoles.map(roleEvidence), explanation.omittedRoles)}
				{#if explanation.gaps.length > 0}
					<div role="group" aria-label="Not known" class="rounded-md border border-amber-500/35 bg-amber-500/5 p-2">
						<h4 class="font-semibold">Not known</h4>
						<ul class="mt-1 flex flex-col gap-0.5">
							{#each explanation.gaps as gap, index (index)}<li class="break-words">{gap.message}</li>{/each}
						</ul>
					</div>
				{/if}
				<p class="text-muted-foreground">{ACCESS_LIMIT}</p>
			{:else if !asked}
				<p class="break-words font-mono">{operationText(target)}</p>
			{/if}
			{#if asked && query.isError && !loading.active}
				<p role="status" class="break-words text-destructive">
					{query.data ? "Access check failed" : "Access explanation unavailable"}: {messageFromError(query.error)}
				</p>
			{/if}
			<div class="flex flex-wrap items-center gap-2">
				<!-- One button through every state, so it keeps the keyboard focus. -->
				<Button variant="outline" size="xs" class="aria-disabled:opacity-50" aria-disabled={asked && query.isFetching}
					onclick={read}>{asked ? "Check again" : "Explain access"}</Button>
				<div role="status" class="flex items-center gap-2 text-muted-foreground">
					{#if loading.shown}
						<Spinner /><span>Checking access</span>
					{:else if explanation}
						<span>{query.isError ? `The decision above is older. It was read ${time(explanation.readAt)}.` : `Decision and evidence read ${time(explanation.readAt)}`}</span>
					{/if}
				</div>
			</div>
		{/if}
	</AreaSection>
</div>
