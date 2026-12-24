<script lang="ts">
	import { untrack } from "svelte";
	import TimestampText from "@/components/TimestampText.svelte";
	import { Badge, Button, Textarea } from "@/components/ui/svelte";
	import type { RbacInspectionSummary } from "@/lib/types";
	import type { RbacBindingIndex, RbacCockpitItem } from "./cockpitModel";
	import RbacReviewBadge from "./RbacReviewBadge.svelte";
	import {
		buildRbacEvidenceFingerprint,
		isReviewableRbacCategory,
		removeRbacReviewRecord,
		rbacReviewSubjectLabels,
		reviewStatus,
		upsertRbacReviewRecord,
		type RbacReviewDisposition,
		type RbacReviewRecord,
	} from "./reviewModel";

	let {
		inspection,
		bindingIndex,
		entry,
		records,
		onRecordsChange,
	}: {
		inspection: RbacInspectionSummary;
		bindingIndex: RbacBindingIndex;
		entry: RbacCockpitItem;
		records: RbacReviewRecord[];
		onRecordsChange: (change: (stored: RbacReviewRecord[]) => RbacReviewRecord[]) => void;
	} = $props();

	let note = $state("");
	let error = $state("");
	let editorKey = "";
	let loadedNote = "";
	const record = $derived(
		records.find(
			(candidate) =>
				candidate.clusterContext === inspection.cluster &&
				candidate.objectKey === entry.key,
		),
	);
	const status = $derived(reviewStatus(record, inspection, entry, bindingIndex));
	const subjects = $derived(rbacReviewSubjectLabels(inspection, entry, bindingIndex));

	$effect(() => {
		const nextKey = `${inspection.cluster}:${entry.key}`;
		const nextNote = record?.note ?? "";
		untrack(() => {
			// Another tab can review the open entry. A note typed here stays.
			const edited = editorKey === nextKey && note.trim() !== loadedNote;
			if (editorKey === nextKey && loadedNote === nextNote) return;
			editorKey = nextKey;
			loadedNote = nextNote;
			if (edited) return;
			note = nextNote;
			error = "";
		});
	});

	function save(disposition: RbacReviewDisposition) {
		const evidenceFingerprint = buildRbacEvidenceFingerprint(inspection, entry, bindingIndex);
		if (!evidenceFingerprint) return;
		try {
			onRecordsChange((stored) =>
				upsertRbacReviewRecord(stored, {
					clusterContext: inspection.cluster,
					objectKey: entry.key,
					evidenceFingerprint,
					disposition,
					note,
					reviewedAt: new Date().toISOString(),
				}),
			);
			error = "";
		} catch (caught) {
			error = caught instanceof Error ? caught.message : String(caught);
		}
	}

	function clearReview() {
		try {
			onRecordsChange((stored) => removeRbacReviewRecord(stored, inspection.cluster, entry.key));
			note = "";
			error = "";
		} catch (caught) {
			error = caught instanceof Error ? caught.message : String(caught);
		}
	}
</script>

{#if isReviewableRbacCategory(entry.category)}
	<section class="rounded-md border bg-card">
		<div class="flex items-center gap-2 border-b border-border px-3 py-2.5">
			<div class="min-w-0 flex-1">
				<p class="text-sm font-semibold">Reviewed context</p>
				<p class="mt-1 text-xs text-muted-foreground">Manual annotation. Risk and evidence stay unchanged.</p>
			</div>
			<RbacReviewBadge {inspection} {bindingIndex} {entry} {records} />
		</div>
		<div class="space-y-2.5 p-3">
			<div>
				<p class="text-[0.625rem] font-semibold uppercase tracking-wide text-muted-foreground">Affected identities</p>
				<div class="mt-1.5 flex flex-wrap gap-1">
					{#each subjects as subject}
						<Badge variant="outline" class="font-mono font-normal">{subject}</Badge>
					{:else}
						<span class="text-xs text-muted-foreground">No subjects found in loaded binding evidence.</span>
					{/each}
				</div>
			</div>
			{#if status === "stale"}
				<p class="rounded-sm border border-amber-500/35 bg-amber-500/10 p-2 text-xs text-amber-700 dark:text-amber-200">
					Evidence changed after this review. Re-review before treating its disposition as active.
				</p>
			{/if}
			<Textarea
				bind:value={note}
				aria-label="RBAC review note"
				aria-invalid={error ? "true" : undefined}
				aria-describedby={error ? "rbac-review-note-error" : undefined}
				placeholder="Why is this access expected or anomalous?"
				rows={3}
			/>
			{#if error}<p id="rbac-review-note-error" role="alert" class="text-xs text-destructive">{error}</p>{/if}
			<div class="flex flex-wrap gap-2">
				<Button size="sm" variant="outline" onclick={() => save("expected")}>Mark expected</Button>
				<Button size="sm" variant="destructive" onclick={() => save("anomalous")}>Mark anomalous</Button>
				{#if record}<Button size="sm" variant="ghost" onclick={clearReview}>Clear review</Button>{/if}
			</div>
			{#if record}
				<p class="text-xs text-muted-foreground">Reviewed <TimestampText value={record.reviewedAt} precision="second" />.</p>
			{/if}
		</div>
	</section>
{/if}
