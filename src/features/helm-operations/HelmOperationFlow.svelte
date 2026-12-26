<script lang="ts">
	import { tick } from "svelte";
	import { Button, Spinner } from "@/components/ui/svelte";
	import type { AreaConnection } from "@/lib/area-props";
	import type { HelmOperationIntent, HelmOperationKind, HelmOperationState } from "@/lib/helm-operations-types";
	import { previewHelmOperation } from "@/lib/tauri-helm-operations";
	import HelmOperationForm, { type HelmFormInput } from "./HelmOperationForm.svelte";
	import HelmOperationReview from "./HelmOperationReview.svelte";
	import HelmOperationRun from "./HelmOperationRun.svelte";
	import type { HelmOperationSession, HelmOperationView } from "./helm-operation-session";

	let { client, context, kubeconfigEnvVar, operation, release, namespaces, ready, dialog, session, view, closeLabel, onClose, onOpenRelease }: AreaConnection & {
		operation: HelmOperationKind;
		/** The open release as it was read when the form opened. Absent for an install. */
		release?: HelmOperationState;
		namespaces?: readonly string[];
		ready: boolean;
		dialog: boolean;
		session: HelmOperationSession;
		view: HelmOperationView | null;
		closeLabel: string;
		onClose: () => void;
		onOpenRelease?: () => void;
	} = $props();

	// svelte-ignore state_referenced_locally -- Only the first value fills the field.
	let input = $state<HelmFormInput>({
		chart: null, release: "", namespace: namespaces?.length === 1 ? namespaces[0] : "", createNamespace: false,
		values: "", keepValues: true, revision: null, keepHistory: false, skipHooks: false,
	});
	let refused = $state.raw<{ message: string; values: string; digest: string } | null>(null);
	let form: HelmOperationForm | undefined = $state();
	let panel: HTMLElement;

	const stage = $derived(!view || view.phase === "failed" ? "form" : view.run ? "run" : view.phase === "checking" ? "checking" : "review");
	/** It speaks about the values that were reviewed, so an edit removes it. */
	const schemaMessage = $derived(refused && refused.values === input.values && refused.digest === input.chart?.digest ? refused.message : null);

	function intent(): HelmOperationIntent | null {
		const expectedRevision = release?.currentRevision;
		const chartDigest = input.chart?.digest;
		if (operation === "install") return chartDigest ? { operation, chartDigest, valuesYaml: input.values, createNamespace: input.createNamespace } : null;
		if (expectedRevision === undefined) return null;
		switch (operation) {
			case "upgrade": return chartDigest ? { operation, chartDigest, valuesYaml: input.values, valuesMode: input.keepValues ? "merge" : "replace", expectedRevision } : null;
			case "rollback": return input.revision === null ? null : { operation, toRevision: input.revision, expectedRevision };
			case "uninstall": return { operation, expectedRevision, keepHistory: input.keepHistory };
		}
	}
	function review() {
		const asked = intent();
		if (!ready || !asked) return;
		const { values, skipHooks } = input;
		const target = release?.target ?? { clusterContext: context, namespace: input.namespace, name: input.release };
		refused = null;
		void session.review(async () => {
			const preview = await previewHelmOperation(client, {
				target, intent: asked, kubeconfigEnvVar,
				...(release && { storageKind: release.storageKind }),
				...(skipHooks && { skipHooks }),
			});
			if (preview.schema === "failed" && "chartDigest" in asked) {
				refused = { message: preview.schemaMessage ?? "The values do not match the chart's schema.", values, digest: asked.chartDigest };
			}
			return preview;
		});
	}

	// The pressed button is gone in the next stage, so the keyboard position moves to its content.
	let shown = "form";
	$effect(() => {
		const next = stage;
		if (next === shown) return;
		shown = next;
		void tick().then(() => {
			if (next !== "form" || !form?.focusProblem()) panel.focus({ preventScroll: next === "run" });
		});
	});
</script>

<div bind:this={panel} tabindex="-1" class="flex min-w-0 flex-col gap-4 outline-none">
	<!-- It stays mounted, so that "Change" finds the input as it was. -->
	<div class={["min-w-0 flex-col gap-4", stage === "form" ? "flex" : "hidden"]}>
		<HelmOperationForm bind:this={form} {client} {operation} {release} {namespaces} bind:input {schemaMessage} error={view?.phase === "failed" ? view.error : null} {ready} {dialog}
			onReview={review} onCancel={dialog ? onClose : undefined} />
	</div>
	{#if stage === "checking"}
		<div role="status" class="flex items-center gap-2 text-xs text-muted-foreground"><Spinner />Rendering and checking with the API server</div>
		<div class="flex justify-end"><Button type="button" variant="outline" onclick={session.change}>Cancel</Button></div>
	{:else if stage === "review" && view}
		<HelmOperationReview {view} {dialog} onConfirm={() => void session.start()} onChange={session.change} onReviewAgain={review} onCheck={() => void session.check()} onClose={dialog ? onClose : undefined} />
	{:else if stage === "run" && view}
		<HelmOperationRun {view} {dialog} {closeLabel} onStop={() => void session.stop()} onCheck={() => void session.check()} {onClose} {onOpenRelease} />
	{/if}
</div>
