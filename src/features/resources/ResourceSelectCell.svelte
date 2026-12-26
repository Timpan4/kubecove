<script lang="ts">
	import { Checkbox, TableCell } from "@/components/ui/svelte";
	import type { ResourceSummary } from "@/lib/types";

	let {
		row,
		checked,
		onSelect,
	}: {
		row: ResourceSummary;
		checked: boolean;
		/** `range` picks every row since the last picked one. */
		onSelect: (row: ResourceSummary, selected: boolean, range: boolean) => void;
	} = $props();

	const NO_UID = "This object has no known UID, so it cannot be picked.";
	const selectable = $derived(Boolean(row.uid));
	let shift = false;

	/** Arrow keys walk the checkboxes. With Shift they take the state of this row along. */
	function walk(event: KeyboardEvent & { currentTarget: HTMLElement }) {
		shift = event.shiftKey;
		const step = event.key === "ArrowDown" ? 1 : event.key === "ArrowUp" ? -1 : 0;
		if (!step) return;
		event.preventDefault();
		const boxes = Array.from(event.currentTarget.closest("table")?.querySelectorAll<HTMLElement>("[data-row-select] button:not(:disabled)") ?? []);
		const next = boxes[boxes.findIndex((box) => event.currentTarget.contains(box)) + step];
		if (!next) return;
		next.focus();
		if (shift && (next.getAttribute("aria-checked") === "true") !== checked) next.click();
	}
</script>

<!-- A click beside the box would otherwise open the row. -->
<TableCell
	class="select-none"
	title={selectable ? undefined : NO_UID}
	data-row-select
	onclick={(event: MouseEvent) => event.stopPropagation()}
	onclickcapture={(event: MouseEvent) => { if (event.detail) shift = event.shiftKey; }}
	onkeydown={walk}
>
	<Checkbox
		{checked}
		disabled={!selectable}
		aria-label={`Select ${row.kind} ${row.name}`}
		onCheckedChange={(selected) => {
			onSelect(row, selected, shift);
			shift = false;
		}}
	/>
</TableCell>
