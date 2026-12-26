<script lang="ts">
	import { createQuery } from "@tanstack/svelte-query";
	import { Archive, Download, ExternalLink } from "lucide-svelte";
	import { untrack } from "svelte";
	import { Input, Button, Checkbox, Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle, Spinner, Tabs, TabsList, TabsTrigger, Textarea } from "@/components/ui/svelte";
	import { createPlanSession, PlanDialog, PlanRunNotice, type PlanView } from "@/features/plans";
	import { deliveryObjectResource } from "@/features/resource-detail/delivery-objects";
	import type { OpenResource } from "@/lib/area-props";
	import { argoConnectionStatusQueryOptions } from "@/lib/argo-application-inspection";
	import { eligibleArgoProfiles, resolveArgoConnectionPolicy } from "@/lib/argo-connection-policy";
	import type { DeliveryProvider } from "@/lib/delivery-types";
	import type { DefinitionRetirementMode } from "@/lib/gitops-definitions-types";
	import { loadingDelay } from "@/lib/loading-delay.svelte";
	import { queryKeys } from "@/lib/queryKeys";
	import { settingsStore } from "@/lib/settings-store";
	import type { TauriClient } from "@/lib/tauri";
	import DefinitionFields from "./DefinitionFields.svelte";
	import DefinitionPreviewView from "./DefinitionPreviewView.svelte";
	import DefinitionTemplates from "./DefinitionTemplates.svelte";
	import { type DefinitionScope, definitionDrafts, isEdited, titleOf } from "./definition-drafts";
	import { canReview, objectTitle, PROVIDER_LABELS, RETIREMENT_MODES } from "./definition-model";
	import { createDefinitionSession, type DefinitionStart, type DefinitionView } from "./definition-session";
	import { downloadFiles } from "./download-files";

	let { client, scope, start, provider, onClose, onOpenResource }: {
		client: TauriClient;
		scope: DefinitionScope;
		/** Null asks for a template first. */
		start: DefinitionStart | null;
		/** Limits the templates. */
		provider?: DeliveryProvider;
		onClose: () => void;
		onOpenResource: OpenResource;
	} = $props();

	const modes: DefinitionRetirementMode[] = ["cascade", "orphan"];
	// The dialog is mounted for one scope and one start.
	const session = untrack(() => createDefinitionSession({ client, scope, drafts: definitionDrafts, serverConnection: () => connectionId }));
	const plan = untrack(() => createPlanSession({ client, onStarted: session.started, onFinished: session.finished }));
	let view = $state.raw<DefinitionView | null>(null);
	let planView: PlanView | null = null;
	$effect(() => session.subscribe((next) => (view = next)));
	$effect(() => plan.subscribe((next) => {
		const closed = planView?.open === true && next?.open !== true;
		planView = next;
		// The result was read, and the draft has nothing left to change.
		if (closed && untrack(() => view?.done)) onClose();
	}));
	$effect(() => {
		untrack(() => { if (start) void session.open(start); });
		return () => {
			plan.reset();
			session.close();
		};
	});

	const draft = $derived(view?.draft ?? null);
	const preview = $derived(view?.preview ?? null);
	const retirement = $derived(view?.retirement ?? null);
	const route = $derived(preview?.route ?? draft?.route);
	const parent = $derived(route?.parent ? { object: route.parent, resource: deliveryObjectResource({ ...route.parent, cluster: scope.context }) } : null);
	const direct = $derived(!route || route.kind === "direct");
	const reason = $derived(preview && direct ? preview.directBlockedReason ?? (canReview(preview) ? null : "Fix the validation errors first.") : null);
	const loading = loadingDelay(() => view?.loading === true);
	const previewing = loadingDelay(() => view?.previewing === true);

	let chosenPath = $state<string | null>(null);
	const file = $derived(draft?.files.find(({ path }) => path === chosenPath) ?? draft?.files[0]);
	let exported = $state.raw<{ of: object; text: string } | null>(null);

	// Only a server that the user already connected is offered, and it is used only when they turn it on.
	const profiles = $derived(scope.workspaceId && draft?.provider === "argo"
		? eligibleArgoProfiles($settingsStore.argoProfiles, scope.context, scope.workspaceId, scope.kubeconfigEnvVar ?? "") : []);
	const statuses = createQuery(() => argoConnectionStatusQueryOptions(client, {
		profiles,
		queryKey: queryKeys.argoConnectionStatuses(scope.context, scope.workspaceId ?? "", profiles.map(({ id }) => id), scope.kubeconfigEnvVar),
		enabled: profiles.length > 0,
	}));
	const connection = $derived(resolveArgoConnectionPolicy({
		profiles, statuses: statuses.data, clusterContext: scope.context, workspaceId: scope.workspaceId ?? "", kubeconfigSourceKey: scope.kubeconfigEnvVar ?? "",
		preference: $settingsStore.argoConnectionPreferences[scope.workspaceId ?? ""],
	}));
	const connectionId = $derived(profiles.length > 0 && connection.transport === "connected" && !connection.unavailable ? connection.connectionId : null);

	const serverHint = $derived(!connectionId ? "Connect an Argo CD server to this workspace to include them."
		: view?.useServer ? undefined : "Turn on Use the connected Argo CD server and preview again to include them.");

	function review() {
		const read = session.reviewRead();
		if (read) void plan.review(read);
	}
	function exportFiles() {
		if (!preview) return;
		downloadFiles(preview.files);
		exported = { of: preview, text: `Exported ${preview.files.map(({ path }) => path).join(", ")}` };
	}
	function openParent() {
		if (!parent?.resource) return;
		onClose();
		onOpenResource(parent.resource);
	}
</script>

<Dialog open onOpenChange={(open: boolean) => { if (!open) onClose(); }}>
	<DialogContent class="max-h-[min(90vh,60rem)] max-w-5xl overflow-y-auto">
		<DialogHeader>
			<DialogTitle>Definition draft</DialogTitle>
			<DialogDescription>
				{#if draft}<span class="wrap-anywhere">{titleOf(draft)} · {PROVIDER_LABELS[draft.provider]} · {scope.context}.</span>{/if}
				A draft changes nothing until you review and apply it.
			</DialogDescription>
		</DialogHeader>

		{#if !draft && view && !view.loading && !view.loadError}
			<DefinitionTemplates {client} {provider} onPick={(template) => void session.open({ template })} />
		{:else if loading.shown}
			<p class="flex items-center gap-2 text-xs text-muted-foreground"><Spinner />Reading the definition</p>
		{:else if view?.loadError}
			<div role="alert" class="flex flex-wrap items-center justify-between gap-2 rounded-md border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive">
				<span class="min-w-0 wrap-anywhere">The definition could not be read. {view.loadError}</span>
				<Button type="button" variant="outline" size="sm" onclick={() => void session.reload()}>Retry</Button>
			</div>
		{/if}

		{#if draft && view}
			{#if route}
				<div role="group" aria-label="Where to change it" class={["min-w-0 rounded-md border p-3 text-xs", direct ? "bg-background/50" : "border-amber-500/35 bg-amber-500/5"]}>
					<h3 class="font-semibold">Where to change it</h3>
					<p class="mt-1.5 wrap-anywhere">{route.message}</p>
					{#if route.source}<p class="mt-1 wrap-anywhere">Source: {route.source}</p>{/if}
					{#if !direct && file}<p class="mt-1 text-muted-foreground">You can still draft and export a change here. KubeCove does not apply it.</p>{/if}
					{#if parent?.resource}
						<Button type="button" variant="outline" size="sm" class="mt-2 h-auto min-h-6 whitespace-normal" onclick={openParent}><ExternalLink data-icon="inline-start" />{`Open ${objectTitle(parent.object)}`}</Button>
					{/if}
				</div>
			{/if}
			{#if draft.unsupportedReason}<p class="wrap-anywhere text-xs">{draft.unsupportedReason}</p>{/if}
			{#if view.liveChanged}
				<p class="rounded-md border border-amber-500/35 bg-amber-500/5 p-3 text-xs">The live definition changed after this draft was started. Check the differences in the preview, or discard the draft to start from the live one.</p>
			{/if}

			{#if retirement}
				<fieldset class="min-w-0 rounded-md border bg-background/50 p-3 text-xs">
					<legend class="px-1 font-semibold">Retire {titleOf(draft)}</legend>
					<div class="flex flex-col gap-2">
						{#each modes as mode (mode)}
							<label class="flex cursor-pointer items-center gap-2"><Input type="radio" class="size-4 shrink-0 p-0" name="definition-retirement" value={mode} checked={retirement.mode === mode} onchange={() => session.retire({ mode })} />{RETIREMENT_MODES[mode]}</label>
						{/each}
					</div>
					<p class="mt-2 text-muted-foreground">The preview compares both ways before anything is deleted.</p>
				</fieldset>
			{:else if file}
				<div class="flex min-w-0 flex-col gap-3">
					<Tabs value={file.path} onValueChange={(path: string) => (chosenPath = path)}>
						<div class="max-w-full overflow-x-auto pb-1"><TabsList variant="line" class="w-max justify-start">
							{#each draft.files as { path } (path)}<TabsTrigger value={path}>{path}</TabsTrigger>{/each}
						</TabsList></div>
					</Tabs>
					<div class="grid min-w-0 gap-4 lg:grid-cols-2">
						{#key file.path}
							<DefinitionFields content={file.content} previewed={view.checked?.files.find(({ path }) => path === file.path)?.content} issues={view.checked?.issues ?? []}
								onEdit={(content) => session.edit(file.path, content)} />
						{/key}
						<Textarea aria-label="Definition YAML" class="max-h-[50vh] min-h-72 overflow-auto font-mono whitespace-pre" wrap="off" spellcheck="false" autocapitalize="off" autocomplete="off"
							value={file.content} oninput={(event: Event & { currentTarget: HTMLTextAreaElement }) => session.edit(file.path, event.currentTarget.value)} />
					</div>
				</div>
			{/if}
			{#if connectionId}
				<label class="flex cursor-pointer items-center gap-2 text-xs">
					<Checkbox checked={view.useServer} aria-label="Use the connected Argo CD server" onCheckedChange={session.setServer} />
					Use the connected Argo CD server
					<span class="text-muted-foreground">It gets this draft to run its generators.</span>
				</label>
			{/if}

			{#if view.previewError}
				<p role="alert" class="wrap-anywhere rounded-md border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive">{view.previewError}</p>
			{/if}
			{#if previewing.shown}<p class="flex items-center gap-2 text-xs text-muted-foreground"><Spinner />Finding everything this draft reaches</p>{/if}
			{#if preview}<DefinitionPreviewView {preview} {serverHint} />{/if}
		{/if}

		<PlanRunNotice session={plan} />
		<div class="sticky -bottom-6 -mx-6 -mb-6 flex flex-col gap-3 border-t bg-surface-2 px-6 py-4">
			{#if reason}<p class="wrap-anywhere text-xs">{reason}</p>{/if}
			{#if exported && exported.of === preview}<p role="status" class="wrap-anywhere text-xs">{exported.text}</p>{/if}
			<div class="flex flex-wrap items-center gap-2">
				{#if draft && view}
					{#if retirement}<Button type="button" variant="ghost" onclick={() => session.retire(null)}>Back to the draft</Button>
					{:else if draft.target && !draft.unsupportedReason && !view.done}<Button type="button" variant="ghost" onclick={() => session.retire({ mode: null })}><Archive data-icon="inline-start" />Retire</Button>{/if}
					{#if !retirement && isEdited(draft) && !view.done}<Button type="button" variant="ghost" onclick={session.restore}>Discard changes</Button>{/if}
				{/if}
				<div class="ml-auto flex flex-wrap items-center justify-end gap-2">
					<Button type="button" variant="outline" onclick={onClose}>Close</Button>
					{#if draft && view && !draft.unsupportedReason && !view.done}
						<Button type="button" variant={preview ? "outline" : "default"} disabled={view.previewing || (retirement !== null && !retirement.mode)} onclick={() => void session.preview()}>Preview</Button>
						{#if preview?.files.length}<Button type="button" variant="outline" onclick={exportFiles}><Download data-icon="inline-start" />Export YAML</Button>{/if}
						{#if preview && direct}
							<Button type="button" variant={retirement ? "destructive" : "default"} disabled={reason !== null} onclick={review}>{retirement ? "Review retirement" : "Review direct change"}</Button>
						{/if}
					{/if}
				</div>
			</div>
		</div>
	</DialogContent>
</Dialog>
<PlanDialog session={plan} subject={retirement ? "retirement" : "definition change"} fixedFailurePolicy />
