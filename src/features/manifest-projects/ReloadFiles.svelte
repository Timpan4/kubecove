<script lang="ts">
	import { Input, Button } from "@/components/ui/svelte";
	import type { PickedFile } from "./project-files";

	// A browser cannot read a changed file or a new one from an old selection, so this asks for the project again.
	let { picked, disabled, onPick }: { picked: readonly PickedFile[]; disabled: boolean; onPick: (picked: readonly PickedFile[]) => void } = $props();

	let input: HTMLInputElement;
	const folder = $derived(picked.some(({ webkitRelativePath }) => webkitRelativePath !== ""));

	function pick() {
		const files = [...(input.files ?? [])];
		// The same selection has to raise another change event.
		input.value = "";
		if (files.length > 0) onPick(files);
	}
</script>

<Button type="button" variant="outline" size="sm" {disabled} title="Choose the project again to read it from disk." onclick={() => input.click()}>Reload files</Button>
<Input {@attach (node: HTMLInputElement) => { input = node; }} type="file" webkitdirectory={folder} multiple hidden class="hidden" aria-label="Project to reload" onchange={pick} />
