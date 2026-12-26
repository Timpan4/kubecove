<script lang="ts" module>
	import type { HelmChartDetails } from "@/lib/helm-operations-types";

	export interface HelmFormInput {
		chart: HelmChartDetails | null;
		release: string;
		namespace: string;
		createNamespace: boolean;
		values: string;
		keepValues: boolean;
		revision: number | null;
		keepHistory: boolean;
		skipHooks: boolean;
	}
</script>

<script lang="ts">
	import { Button, Checkbox, Input, Textarea } from "@/components/ui/svelte";
	import type { HelmOperationKind, HelmOperationState } from "@/lib/helm-operations-types";
	import type { TauriClient } from "@/lib/tauri-runtime";
	import { parseYamlErrors } from "@/lib/yamlFormat";
	import ChartPicker from "./ChartPicker.svelte";
	import OperationFooter from "./OperationFooter.svelte";
	import OperationLines from "./OperationLines.svelte";
	import OperationSection from "./OperationSection.svelte";
	import { CONDITION_LABELS, namespaceError, OPERATION_TEXT, problemText, releaseNameError, valueProblems, type ValueProblem } from "./helm-operations-model";

	let { client, operation, release, namespaces = [], input = $bindable(), schemaMessage, error, ready, dialog, onReview, onCancel }: {
		client: TauriClient;
		operation: HelmOperationKind;
		/** The open release. Absent for an install. */
		release?: HelmOperationState;
		namespaces?: readonly string[];
		input: HelmFormInput;
		/** What the chart's schema refuses in exactly these values. */
		schemaMessage: string | null;
		error: string | null;
		ready: boolean;
		dialog: boolean;
		onReview: () => void;
		onCancel?: () => void;
	} = $props();

	const id = $props.id();
	const text = $derived(OPERATION_TEXT[operation]);
	const usesChart = $derived(operation === "install" || operation === "upgrade");
	const earlier = $derived((release?.revisions ?? []).filter(({ revision }) => revision !== release?.currentRevision));
	const nameError = $derived(operation === "install" ? releaseNameError(input.release) : null);
	const placeError = $derived(operation === "install" ? namespaceError(input.namespace) : null);
	const problems = $derived.by((): ValueProblem[] => {
		if (schemaMessage !== null) return valueProblems(schemaMessage, input.values);
		return parseYamlErrors(input.values).errors.map(({ message, pos }) => ({
			path: "YAML", message, line: input.values.slice(0, pos[0]).split("\n").length, range: pos,
		}));
	});
	const complete = $derived.by(() => {
		if (operation === "rollback") return input.revision !== null;
		if (operation === "uninstall") return true;
		if (!input.chart) return false;
		return operation === "upgrade" || (input.release !== "" && input.namespace !== "" && !nameError && !placeError);
	});

	let form: HTMLFormElement;
	function show({ range }: ValueProblem) {
		const field = form.querySelector("textarea");
		if (!field || !range) return;
		field.focus();
		field.setSelectionRange(range[0], range[1]);
	}
	/** After a review that refused the values, the first of them is the place to go on. */
	export function focusProblem(): boolean {
		const [first] = problems;
		if (!usesChart || !first) return false;
		if (first.range) show(first);
		else form.querySelector("textarea")?.focus();
		return true;
	}
</script>

{#snippet choice(label: string, description: string, checked: boolean, set: (checked: boolean) => void)}
	<label class="flex items-start gap-2 text-xs">
		<Checkbox class="mt-0.5" aria-label={label} {checked} onCheckedChange={set} />
		<span class="min-w-0"><span class="font-medium">{label}</span><span class="block text-muted-foreground">{description}</span></span>
	</label>
{/snippet}

<div class="contents">
	{#if usesChart}
		<!-- The picker has forms of its own, so it stays outside this one. -->
		<ChartPicker {client} bind:chart={input.chart} initialName={release?.revisions[0]?.chart?.name} />
	{/if}
	<form bind:this={form} class="flex min-w-0 flex-col gap-4" onsubmit={(event) => { event.preventDefault(); if (complete && ready) onReview(); }}>
		{#if operation === "install"}
			<div class="grid gap-3 sm:grid-cols-2">
				<label class="grid content-start gap-1 text-xs text-muted-foreground">Release name<Input bind:value={input.release} autocomplete="off" spellcheck="false" aria-invalid={nameError !== null} aria-describedby={nameError ? `${id}-name` : undefined} />
				</label>
				<label class="grid content-start gap-1 text-xs text-muted-foreground">Namespace<Input bind:value={input.namespace} list={`${id}-namespaces`} autocomplete="off" spellcheck="false" aria-invalid={placeError !== null} aria-describedby={placeError ? `${id}-namespace` : undefined} />
				</label>
				<datalist id={`${id}-namespaces`}>{#each namespaces as name (name)}<option value={name}></option>{/each}</datalist>
				{#if nameError}<p id={`${id}-name`} class="text-xs text-destructive">{nameError}</p>{/if}
				{#if placeError}<p id={`${id}-namespace`} class="text-xs text-destructive sm:col-start-2">{placeError}</p>{/if}
			</div>
			{@render choice("Create the namespace", "Only if it does not exist yet.", input.createNamespace, (checked) => (input.createNamespace = checked))}
		{/if}
		{#if usesChart}
			{#if operation === "upgrade"}
				{#if release?.values.length}
					<OperationSection title="Current values">
						<OperationLines lines={release.values.map(({ path, value, redacted }) => ({ label: path, value: redacted ? "Value hidden" : (value ?? "") }))} />
					</OperationSection>
				{/if}
				{@render choice("Keep current values", "The values below change or add to them. Without this, they are dropped.", input.keepValues, (checked) => (input.keepValues = checked))}
			{/if}
			<div class="grid gap-1 text-xs">
				<label class="text-muted-foreground" for={`${id}-values`}>Values</label>
				<Textarea id={`${id}-values`} bind:value={input.values} rows={8} wrap="off" class="max-h-80 min-h-32 overflow-auto font-mono" autocomplete="off" autocapitalize="off" spellcheck="false"
					placeholder={operation === "upgrade" ? "YAML. Leave empty to change only the chart." : "YAML. Leave empty to use the chart's default values."}
					aria-invalid={problems.length > 0} aria-describedby={problems.length ? `${id}-problems` : undefined} />
				{#if problems.length}
					<ul id={`${id}-problems`} class="flex flex-col gap-1 text-destructive">
						{#each problems as problem, index (index)}
							<li class="flex flex-wrap items-center gap-x-2"><span class="min-w-0 wrap-anywhere">{problemText(problem)}</span>{#if problem.range}<Button type="button" variant="ghost" size="sm" aria-label={`Show ${problem.path} in the values`} onclick={() => show(problem)}>Show</Button>{/if}</li>
						{/each}
					</ul>
				{/if}
			</div>
		{/if}
		{#if operation === "rollback"}
			<div role="radiogroup" aria-label="Roll back to" class="flex max-h-80 flex-col gap-1.5 overflow-y-auto">
				{#each earlier as { revision, status, chart, description, rollbackBlockedReason } (revision)}
					<label class="flex flex-wrap items-center gap-x-2 gap-y-1 rounded-md border px-3 py-2 text-xs">
						<Input type="radio" class="size-4 shrink-0 p-0" name={`${id}-revision`} aria-label={`Revision ${revision}`} aria-describedby={`${id}-revision-${revision}`} disabled={rollbackBlockedReason !== undefined} checked={input.revision === revision} onchange={() => (input.revision = revision)} />
						<span class="font-medium">Revision {revision}</span>
						<span id={`${id}-revision-${revision}`} class="min-w-0 flex-1 wrap-anywhere text-muted-foreground">{[chart && `${chart.name} ${chart.version}`, CONDITION_LABELS[status], description, rollbackBlockedReason].filter(Boolean).join(". ")}</span>
					</label>
				{/each}
			</div>
		{/if}
		{#if operation === "uninstall"}
			{@render choice("Keep release history", "The release stays in the history as uninstalled.", input.keepHistory, (checked) => (input.keepHistory = checked))}
		{/if}
		{@render choice("Skip hooks", "Run none of the jobs that the chart ties to this operation.", input.skipHooks, (checked) => (input.skipHooks = checked))}
		<OperationFooter {dialog}>
			{#if error}<p role="alert" class="wrap-anywhere rounded-md border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive">{error}</p>{/if}
			<div class="flex flex-wrap items-center justify-end gap-2">
				<span class="mr-auto text-xs text-muted-foreground">A review writes nothing.</span>
				{#if onCancel}<Button type="button" variant="outline" onclick={onCancel}>Cancel</Button>{/if}
				<Button type="submit" disabled={!complete || !ready}>Review {text.noun}</Button>
			</div>
		</OperationFooter>
	</form>
</div>
