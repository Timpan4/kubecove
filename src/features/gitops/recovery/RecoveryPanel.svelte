<script lang="ts">
	import { Badge, Button, Spinner } from "@/components/ui/svelte";
	import { formatExactTimestamp } from "@/components/timestamp-format";
	import { settingsStore } from "@/lib/settings-store";
	import { RECOVERY_VERDICTS, recoveryBadge, recoveryOperationText, recoveryStageText } from "./recovery-presentation";
	import type { TrackedRecovery } from "./recovery-tracker";

	let { recovery, onCheck, answerShown = false }: {
		recovery: TrackedRecovery;
		onCheck: () => void;
		/** The caller already shows why the answer to the submission is not known. */
		answerShown?: boolean;
	} = $props();
	const report = $derived(recovery.report);
	const submittedAt = $derived(recovery.operation.request.submittedAt);
	const operation = $derived(recoveryOperationText(recovery.operation, formatExactTimestamp(submittedAt, $settingsStore.timestampTimezone, "second") ?? submittedAt));
</script>

<section aria-label="Recovery" class="min-w-0 rounded-lg border bg-surface-1 p-3 text-xs">
	<div class="flex flex-wrap items-center justify-between gap-2">
		<div class="flex items-center gap-2">
			<h3 class="font-semibold uppercase tracking-wide text-muted-foreground">Recovery</h3>
			{#if recovery.unconfirmed !== null}<Badge variant="outline">Unconfirmed</Badge>{:else if report}<Badge variant={recoveryBadge(report.verdict)}>{RECOVERY_VERDICTS[report.verdict]}</Badge>{/if}
			{#if recovery.reading}<Spinner class="size-3.5" />{/if}
		</div>
		<Button type="button" size="xs" variant="outline" disabled={recovery.reading} onclick={onCheck}>Check again</Button>
	</div>
	<p class="mt-1 break-words text-muted-foreground">{operation}</p>
	{#if recovery.unconfirmed !== null && !answerShown}<p class="mt-1.5 break-words">{recovery.unconfirmed}</p>{/if}
	<p class="mt-1.5 break-words" role="status" aria-live="polite">{report?.summary ?? (recovery.error ? "" : "Reading what the controller reports…")}</p>
	{#if recovery.error}
		<p class="mt-1 break-words text-destructive">The result could not be read. {recovery.error}</p>
	{/if}
	{#if report}
		<ol class="mt-2 divide-y rounded-md border">
			{#each report.stages as stage (stage.kind)}
				{@const text = recoveryStageText(stage)}
				<li class="p-2" aria-label="{text.label}: {text.state}">
					<div class="flex items-center justify-between gap-2">
						<span class="font-medium">{text.label}</span>
						<span class={stage.state === "failed" ? "font-medium text-destructive" : "text-muted-foreground"}>{text.state}</span>
					</div>
					{#if stage.state !== "notApplicable"}<p class="mt-0.5 break-words text-muted-foreground">{stage.message}</p>{/if}
				</li>
			{/each}
		</ol>
		{#each report.gaps as gap}
			<p class="mt-1.5 break-words text-muted-foreground">Not verified: {gap.message}</p>
		{/each}
	{/if}
	{#if recovery.following && report?.verdict === "notRecovered"}
		<p class="mt-1.5 text-muted-foreground">KubeCove keeps checking, because the workload can still recover.</p>
	{/if}
	{#if !recovery.following && report?.verdict !== "recovered" && report?.verdict !== "completed"}
		<p class="mt-1.5 text-muted-foreground">KubeCove stopped checking. Use Check again to read the current state.</p>
	{/if}
</section>
