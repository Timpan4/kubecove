<script lang="ts">
	import { Select, SelectContent, SelectGroup, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/svelte";

	let { label, value, options, onChange }: {
		label: string;
		value: string;
		options: { value: string; label: string }[];
		onChange: (value: string) => void;
	} = $props();
</script>

<Select {value} items={options} onValueChange={(next: string) => { if (next) onChange(next); }}>
	<SelectTrigger ariaLabel={label} class="max-w-56"><SelectValue placeholder={label} /></SelectTrigger>
	<SelectContent>
		<SelectGroup>
			{#each options as option (option.value)}<SelectItem value={option.value}>{option.label}</SelectItem>{/each}
		</SelectGroup>
	</SelectContent>
</Select>
