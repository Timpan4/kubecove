<script lang="ts">
	import StatusLabel from "@/components/design/StatusLabel.svelte";
	import type { RbacInspectionSummary } from "@/lib/types";
	import type { RbacBindingIndex, RbacCockpitItem } from "./cockpitModel";
	import {
		findRbacReviewRecord,
		isReviewableRbacCategory,
		reviewStatus,
		type RbacReviewRecord,
	} from "./reviewModel";

	let {
		inspection,
		bindingIndex,
		entry,
		records,
	}: {
		inspection: RbacInspectionSummary;
		bindingIndex: RbacBindingIndex;
		entry: RbacCockpitItem;
		records: RbacReviewRecord[];
	} = $props();

	const record = $derived(
		findRbacReviewRecord(records, inspection.cluster, entry.key),
	);
	const status = $derived(reviewStatus(record, inspection, entry, bindingIndex));
	const label = $derived(
		status === "stale"
			? "Review stale"
			: status === "active"
				? record?.disposition === "expected"
					? "Expected"
					: "Anomalous"
				: "Unreviewed",
	);
	const tone = $derived(status === "stale" ? "warning"
		: status !== "active" ? "neutral"
		: record?.disposition === "expected" ? "success"
		: record?.disposition === "anomalous" ? "error" : "neutral");
</script>

{#if isReviewableRbacCategory(entry.category)}
	<StatusLabel {tone} {label} />
{/if}
