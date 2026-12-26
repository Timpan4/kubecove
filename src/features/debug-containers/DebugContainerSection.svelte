<script lang="ts">
	import { createQuery, useQueryClient } from "@tanstack/svelte-query";
	import { untrack } from "svelte";
	import AreaSection from "@/components/AreaSection.svelte";
	import { STATUS_BADGE_STYLES } from "@/components/status-badge-styles";
	import { Badge, Button, Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle, Spinner } from "@/components/ui/svelte";
	import { hasSession, sessionDock } from "@/features/session-dock/dock.svelte";
	import type { AreaDetailProps } from "@/lib/area-props";
	import { messageFromError } from "@/lib/error-redaction";
	import { loadingDelay } from "@/lib/loading-delay.svelte";
	import { queryKeys } from "@/lib/queryKeys";
	import { getDebugContainerState, getDebugContainerStatus } from "@/lib/tauri-debug-containers";
	import DebugContainerForm from "./DebugContainerForm.svelte";
	import DebugContainerReview from "./DebugContainerReview.svelte";
	import { createDebugContainerSession, type DebugReview } from "./debug-container-session";
	import {
		containerFacts,
		type DebugDraft,
		debugContainers,
		debugPodTarget,
		debugRequest,
		initialDraft,
		isStarting,
		lostPod,
		missingText,
		podTitle,
		pollInterval,
		REPLACED,
		statusText,
		statusTone,
		unavailableReason,
		watchedContainers,
	} from "./debug-containers-model";
	import { takeDebugRequest } from "./debug-request.svelte";
	import { debugPodKey, getDebugSubmissions } from "./debug-submissions";

	let { client, kubeconfigEnvVar, target: pod, replaced, hasEphemeralContainers, active }: AreaDetailProps = $props();

	const queryClient = useQueryClient();
	const submissions = getDebugSubmissions(queryClient);
	const target = $derived(debugPodTarget(pod));
	const submission = $derived(target ? $submissions.get(debugPodKey(target, kubeconfigEnvVar)) : undefined);
	/** The form was opened. A Pod without debug containers costs no read before that. */
	let asked = $state(false);
	const wanted = $derived(asked || hasEphemeralContainers || submission !== undefined);
	const stateQuery = createQuery(() => {
		const current = target;
		return {
			queryKey: queryKeys.debugContainerState(pod, kubeconfigEnvVar, pod.uid),
			queryFn: async () => {
				if (!current) throw new Error("The Pod is not known yet.");
				return getDebugContainerState(client, { target: current, kubeconfigEnvVar });
			},
			enabled: wanted && active && current !== null && !replaced,
			retry: false,
			// The next opening of this Pod starts without a read again.
			gcTime: 0,
			staleTime: 0,
		};
	});
	const watched = $derived(watchedContainers(stateQuery.data, submission?.container));
	const statusQuery = createQuery(() => {
		const current = target;
		const names = watched;
		return {
			queryKey: queryKeys.debugContainerStatus(pod, kubeconfigEnvVar, pod.uid, names),
			queryFn: async () => {
				if (!current) throw new Error("The Pod is not known yet.");
				return new Map(await Promise.all(names.map(async (container) =>
					[container, await getDebugContainerStatus(client, { target: current, container, kubeconfigEnvVar })] as const)));
			},
			enabled: active && current !== null && !replaced && names.length > 0,
			refetchInterval: (query) => pollInterval(query.state.data),
			retry: false,
			staleTime: 0,
		};
	});
	const loading = loadingDelay(() => stateQuery.isLoading);

	const session = untrack(() => createDebugContainerSession({
		client,
		onSubmitted: (request, result) => {
			submissions.record(debugPodKey(request.target, request.kubeconfigEnvVar), result);
			dialogOpen = false;
			void stateQuery.refetch();
		},
		onRefused: () => void stateQuery.refetch(),
	}));
	let review = $state.raw<DebugReview | null>(null);
	let dialogOpen = $state(false);
	/** Null until the user changes a choice. It stays for the next time the form opens. */
	let changed = $state.raw<DebugDraft | null>(null);
	let section = $state<HTMLElement | null>(null);
	let dialogBody = $state<HTMLElement | null>(null);
	$effect(() => session.subscribe((next) => (review = next)));
	// A review that is left behind can no longer be submitted.
	$effect(() => () => session.leave());
	$effect(() => {
		if (active && takeDebugRequest(pod)) untrack(openForm);
	});
	// The form's button is gone once its review shows, and the keyboard position with it.
	$effect(() => {
		if (review) dialogBody?.focus();
	});

	const options = $derived(stateQuery.data);
	const draft = $derived(changed ?? (options ? initialDraft(options) : null));
	const request = $derived(target && draft ? debugRequest(target, draft, kubeconfigEnvVar) : null);
	const blocked = $derived(options ? unavailableReason(options) : null);
	const observed = $derived(statusQuery.data);
	const lost = $derived(replaced ? REPLACED : lostPod(observed));
	const rows = $derived(debugContainers(
		options ? { data: options, at: stateQuery.dataUpdatedAt } : null,
		observed ? { data: observed, at: statusQuery.dataUpdatedAt } : null,
	));
	const requested = $derived(rows.find(({ name }) => name === submission?.container));
	const missing = $derived(submission && !requested && observed?.get(submission.container) && !lost ? missingText(submission.container) : null);
	const unconfirmed = $derived(submission?.submission === "unconfirmed");
	const stateError = $derived(stateQuery.isError ? messageFromError(stateQuery.error) : null);
	const checking = $derived(stateQuery.isFetching || statusQuery.isFetching);

	function openForm() {
		dialogOpen = true;
		asked = true;
		if (options || stateError) void stateQuery.refetch();
	}
	function close() {
		if (review?.status === "submitting") return;
		session.close();
		dialogOpen = false;
	}
	function check() {
		void stateQuery.refetch();
		if (watched.length > 0) void statusQuery.refetch();
	}
	function attach(container: string) {
		const open = sessionDock.tabs.find((tab) => tab.attach && tab.container === container && tab.podUid === pod.uid && tab.resource.cluster === pod.cluster && hasSession(tab));
		if (open) sessionDock.show(open.key);
		else sessionDock.startExec({ resource: pod, podUid: pod.uid, kubeconfigSourceKey: kubeconfigEnvVar, container, command: [], attach: true });
	}
	/** The form can be opened from the Exec tab, whose button is hidden by now. */
	function returnFocus(event: Event) {
		event.preventDefault();
		section?.querySelector<HTMLElement>("[data-debug-open]")?.focus();
	}
</script>

{#snippet failure(message: string)}
	<div role="alert" class="flex flex-wrap items-center justify-between gap-2 rounded-md border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive">
		<span class="min-w-0 wrap-anywhere">{message}</span>
		{#if !message.includes(REPLACED)}
			<Button variant="outline" size="sm" disabled={stateQuery.isFetching} onclick={() => void stateQuery.refetch()}>Retry</Button>
		{/if}
	</div>
{/snippet}

<div bind:this={section} class="min-w-0">
	<AreaSection title="Debug containers">
		<p class="text-muted-foreground">Add a container with a shell and tools to this running Pod. It stays until the Pod is deleted.</p>
		{#if lost}
			<p role="status" class="rounded-md border border-amber-500/35 bg-amber-500/5 p-3">{lost}</p>
		{:else if !target}
			<p class="text-muted-foreground">Available once this Pod's details are loaded.</p>
		{/if}
		{#if stateError && !lost}{@render failure(stateError)}{/if}
		{#if statusQuery.isError && !lost}<p role="alert" class="wrap-anywhere text-destructive">The status could not be read. {messageFromError(statusQuery.error)}</p>{/if}

		<!-- Once the container ran, its own row says more. -->
		{#if submission && (unconfirmed || !requested || isStarting(requested))}
			<div role="status" class={["rounded-md border p-3", unconfirmed && !requested ? "border-amber-500/35 bg-amber-500/5" : "bg-background/70"]}>
				<p class="font-semibold">{unconfirmed && requested ? "Debug container found" : unconfirmed ? "Result unconfirmed" : "Debug container added"}</p>
				{#if unconfirmed && requested}
					<p class="mt-1 wrap-anywhere">A later read shows {submission.container} in the Pod.</p>
				{:else if unconfirmed && missing}
					<p class="mt-1 wrap-anywhere">KubeCove did not resend the request.</p>
				{:else}
					<p class="mt-1 wrap-anywhere">{submission.message}</p>
				{/if}
				{#if missing}<p class="mt-1 wrap-anywhere">{missing}</p>{/if}
			</div>
		{/if}

		{#if rows.length > 0}
			<div class="divide-y">
				{#each rows as row (row.name)}
					{@const badge = STATUS_BADGE_STYLES[statusTone(row)]}
					<div role="group" aria-label={row.name} class="flex flex-wrap items-center justify-between gap-2 py-2 first:pt-0 last:pb-0">
						<div class="flex min-w-0 flex-1 basis-48 flex-col gap-1">
							<div class="flex flex-wrap items-center gap-2">
								<span class="font-mono font-semibold wrap-anywhere">{row.name}</span>
								<Badge variant={badge.variant} class={badge.className}>{statusText(row)}</Badge>
							</div>
							<p class="wrap-anywhere text-muted-foreground">{containerFacts(row, options?.hostProcesses ?? false)}</p>
							{#if row.message}<p class="wrap-anywhere">{row.message}</p>{/if}
							{#if row.reason === "ImagePullBackOff" || row.reason === "ErrImagePull"}
								<p class="text-muted-foreground">Check the image name and registry access. To use another image, add a new debug container.</p>
							{/if}
						</div>
						<Button variant="outline" size="sm" aria-label={`Attach to ${row.name}`} disabled={!row.attachable || lost !== null} onclick={() => attach(row.name)}>Attach</Button>
					</div>
				{/each}
			</div>
			{#if rows.some(({ attachable }) => attachable)}
				<p class="text-muted-foreground">Attach opens the shell in the dock. Closing its tab detaches. Type exit to end the shell.</p>
			{/if}
		{:else if options && !missing}
			<p class="text-muted-foreground">This Pod has no debug containers.</p>
		{:else if loading.shown}
			<p class="flex items-center gap-2 text-muted-foreground"><Spinner />Reading debug containers</p>
		{/if}

		<div class="flex flex-wrap items-center gap-2">
			<Button data-debug-open variant="outline" size="sm" disabled={!target || lost !== null} onclick={openForm}>Debug container…</Button>
			{#if submission || rows.length > 0}
				<Button variant="ghost" size="sm" aria-busy={checking} disabled={!target || replaced} onclick={check}>Check again</Button>
			{/if}
		</div>
	</AreaSection>
</div>

<Dialog open={dialogOpen} onOpenChange={(open: boolean) => { if (!open) close(); }}>
	<!-- A dismissal while the request is sent would hide its refusal. -->
	<DialogContent
		class="max-h-[min(85vh,52rem)] max-w-2xl overflow-y-auto"
		escapeKeydownBehavior={review?.status === "submitting" ? "ignore" : "close"}
		interactOutsideBehavior={review?.status === "submitting" ? "ignore" : "close"}
		onCloseAutoFocus={returnFocus}
	>
		<div bind:this={dialogBody} tabindex="-1" class="grid min-w-0 gap-4 outline-none">
			{#if review}
				<DebugContainerReview
					{review}
					onSubmit={() => void session.submit()}
					onCancel={close}
					onChangeOptions={() => session.close()}
					onReviewAgain={() => review && void session.review(review.request)}
				/>
			{:else}
				<DialogHeader>
					<DialogTitle>Debug container</DialogTitle>
					<DialogDescription class="wrap-anywhere">
						{target ? `Add a container with a shell to ${podTitle(target)} in ${target.clusterContext}. You review it before anything is added.` : "This Pod is not loaded."}
					</DialogDescription>
				</DialogHeader>
				{#if stateError}
					{@render failure(stateError)}
				{:else if !options || !draft}
					<p class="flex items-center gap-2 text-xs text-muted-foreground"><Spinner />Reading what this Pod allows</p>
				{:else}
					{#if blocked}<p class="wrap-anywhere rounded-md border border-amber-500/35 bg-amber-500/5 p-3 text-xs">{blocked}</p>{/if}
					<DebugContainerForm {options} {draft} disabled={blocked !== null} onChange={(next) => (changed = next)} />
				{/if}
				<div class="flex flex-wrap justify-end gap-2">
					<Button variant="outline" onclick={close}>Cancel</Button>
					<Button disabled={!request || !options || blocked !== null || stateError !== null || lost !== null} onclick={() => request && void session.review(request)}>Review</Button>
				</div>
			{/if}
		</div>
	</DialogContent>
</Dialog>
