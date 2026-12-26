<script lang="ts">
	import { FilePenLine } from "lucide-svelte";
	import { untrack } from "svelte";
	import AreaPage from "@/components/AreaPage.svelte";
	import { Button, Empty, EmptyDescription, EmptyHeader, EmptyTitle } from "@/components/ui/svelte";
	import { createPlanSession, PlanDialog, PlanRunNotice } from "@/features/plans";
	import type { AreaPageProps } from "@/lib/area-props";
	import DefinitionDialog from "./DefinitionDialog.svelte";
	import DefinitionTemplates from "./DefinitionTemplates.svelte";
	import { type DefinitionDraft, definitionDrafts, draftsIn, titleOf } from "./definition-drafts";
	import { PROVIDER_LABELS } from "./definition-model";
	import type { DefinitionStart } from "./definition-session";

	let { client, context, kubeconfigEnvVar, ready, workspaceId, onOpenResource, onBack }: AreaPageProps & {
		workspaceId?: string;
		onBack: () => void;
	} = $props();

	const scope = $derived({ context, kubeconfigEnvVar, workspaceId });
	let all = $state.raw<readonly DefinitionDraft[]>([]);
	$effect(() => definitionDrafts.subscribe((drafts) => (all = drafts)));
	const drafts = $derived(draftsIn(all, scope));
	let start = $state.raw<DefinitionStart | null>(null);

	// A run goes on after its dialog is closed, and this page is where it is found again.
	const plan = untrack(() => createPlanSession({ client }));
	let runError = $state<string | null>(null);
	async function findRun() {
		plan.reset();
		runError = await plan.reconnect((run) => run.kind === "gitOpsDefinition" && run.clusterContext === context);
	}
	$effect(() => {
		if (ready) untrack(() => void findRun());
	});
	$effect(() => () => plan.reset());

	function close() {
		start = null;
		void findRun();
	}
</script>

<AreaPage icon={FilePenLine} title="Definitions" {context} backLabel="Back to GitOps" {onBack}>
	<PlanRunNotice session={plan} />
	{#if runError}
		<p role="alert" class="wrap-anywhere rounded-md border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive">Earlier runs could not be read. {runError}</p>
	{/if}
	<section aria-label="Templates" class="flex flex-col gap-3 rounded-lg border bg-surface-1 p-4">
		<div>
			<h3 class="font-heading text-sm font-semibold">Start from a template</h3>
			<p class="text-xs text-muted-foreground">To change or retire an existing definition, open it from Argo CD or Flux and choose Edit definition.</p>
		</div>
		<DefinitionTemplates {client} disabled={!ready} onPick={(template) => (start = { template })} />
	</section>
	<section aria-label="Open drafts" class="flex flex-col gap-2">
		<h3 class="font-heading text-sm font-semibold">Open drafts</h3>
		{#if drafts.length}
			<ul class="divide-y rounded-lg border bg-surface-1">
				{#each drafts as draft (draft.id)}
					{@const title = titleOf(draft)}
					<li class="flex flex-wrap items-center gap-2 px-4 py-2.5 text-xs" aria-label={title}>
						<span class="min-w-0 flex-1 wrap-anywhere"><span class="text-sm font-medium" data-definition-draft>{title}</span> <span class="text-muted-foreground">{PROVIDER_LABELS[draft.provider]} · {draft.target ? "Changes an existing definition" : "New"}</span></span>
						<Button type="button" variant="outline" size="sm" aria-label={`Open draft ${title}`} disabled={!ready} onclick={() => (start = { draftId: draft.id })}>Open</Button>
						<Button type="button" variant="ghost" size="sm" aria-label={`Discard draft ${title}`} onclick={() => definitionDrafts.discard(draft.id)}>Discard</Button>
					</li>
				{/each}
			</ul>
			<p class="text-xs text-muted-foreground">Drafts stay in this window until you close or reload it. Export one to keep it.</p>
		{:else}
			<Empty class="min-h-40 border border-dashed bg-surface-1/50">
				<EmptyHeader>
					<EmptyTitle>No drafts</EmptyTitle>
					<EmptyDescription>A draft that you changed and closed is listed here.</EmptyDescription>
				</EmptyHeader>
			</Empty>
		{/if}
	</section>
</AreaPage>

{#if start}<DefinitionDialog {client} {scope} {start} onClose={close} {onOpenResource} />{/if}
<PlanDialog session={plan} subject="definition change" />
