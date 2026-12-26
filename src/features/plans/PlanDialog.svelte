<script lang="ts">
	import { Button, Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle, Spinner } from "@/components/ui/svelte";
	import PlanReview from "./PlanReview.svelte";
	import PlanRunView from "./PlanRunView.svelte";
	import { isActiveRun, planSubject } from "./plan-model";
	import type { PlanSession, PlanView } from "./plan-session";

	let {
		session,
		subject,
		fixedFailurePolicy = false,
	}: {
		session: PlanSession;
		/** A noun phrase in the middle of a sentence, such as "manifests". Without it the text comes from the Plan. */
		subject?: string;
		/** The backend decides what a failure does, so the review states it and offers no choice. */
		fixedFailurePolicy?: boolean;
	} = $props();

	let view = $state.raw<PlanView | null>(null);
	$effect(() => session.subscribe((next) => (view = next)));

	const plan = $derived(view?.preview ?? view?.run ?? null);
	const what = $derived(subject ?? (plan ? planSubject(plan) : "plan"));
	const starting = $derived(view?.phase === "starting");
	const title = $derived.by(() => {
		if (!view?.run) return `Review ${what}`;
		const name = `${what.charAt(0).toUpperCase()}${what.slice(1)}`;
		return view.phase !== "lost" && isActiveRun(view.run) ? `${name} progress` : `${name} result`;
	});
	const description = $derived.by(() => {
		if (view?.run) return isActiveRun(view.run) && view.phase !== "lost" ? "The run goes on when you hide it or leave this page." : "What Kubernetes answered for each object.";
		switch (view?.phase) {
			case "checking": return "Checking every object with the API server. Nothing changes.";
			case "failed": return "This Plan did not start.";
			case "unknown": return "It is not known whether this Plan started.";
			default: return "Nothing has changed yet. Check the objects and their order.";
		}
	});
</script>

{#if view?.open}
	<Dialog open onOpenChange={(open: boolean) => { if (!open) session.close(); }}>
		<!-- A dismissal while the start is sent would hide its answer. -->
		<DialogContent
			class="max-h-[min(85vh,52rem)] max-w-3xl overflow-y-auto"
			escapeKeydownBehavior={starting ? "ignore" : "close"}
			interactOutsideBehavior={starting ? "ignore" : "close"}
		>
			<DialogHeader>
				<DialogTitle class="wrap-anywhere">{title}</DialogTitle>
				<DialogDescription>{description}</DialogDescription>
			</DialogHeader>
			{#if view.run}
				<PlanRunView run={view.run} lost={view.phase === "lost"} error={view.error} stopping={view.stopping} paused={view.paused}
					onStop={() => void session.stop()} onCheck={() => void session.check()} onClose={session.close} />
			{:else if view.phase === "checking"}
				<div class="flex items-center gap-2 text-xs text-muted-foreground"><Spinner />Checking with the API server</div>
				<div class="flex justify-end"><Button type="button" variant="outline" onclick={session.close}>Cancel</Button></div>
			{:else if view.preview && (view.phase === "ready" || starting)}
				<PlanReview preview={view.preview} busy={starting} error={view.error} onConfirm={() => void session.start()} onCancel={session.close}
					onReviewAgain={() => void session.reviewAgain()} onFailureChange={fixedFailurePolicy ? undefined : (policy) => void session.setFailurePolicy(policy)} />
			{:else}
				{#if view.error}
					<p role="alert" class="wrap-anywhere rounded-md border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive">{view.error}</p>
				{/if}
				<div class="flex flex-wrap items-center justify-end gap-2">
					<Button type="button" variant="outline" onclick={session.close}>Close</Button>
					{#if view.phase === "unknown"}<Button type="button" onclick={() => void session.check()}>Check again</Button>
					{:else}<Button type="button" onclick={() => void session.reviewAgain()}>Review again</Button>{/if}
				</div>
			{/if}
		</DialogContent>
	</Dialog>
{/if}
