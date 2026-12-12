<script lang="ts">
	import { Input, Select, SelectContent, SelectGroup, SelectItem, SelectTrigger } from "@/components/ui/svelte";

	let {
		label, placeholder, value, selected, options, onChange, onPick,
		"aria-invalid": invalid,
		"aria-describedby": describedBy,
	}: {
		label: string;
		placeholder: string;
		value: string;
		selected?: string;
		"aria-invalid"?: boolean;
		"aria-describedby"?: string;
		options: readonly string[];
		onChange: (value: string) => void;
		onPick?: (value: string) => void;
	} = $props();
	const selection = $derived(selected ?? value);

	function type(event: Event) {
		if (event.currentTarget instanceof HTMLInputElement) onChange(event.currentTarget.value);
	}
</script>

<div class="flex min-w-0 items-center gap-1">
	<Input {value} {placeholder} aria-label={label} aria-invalid={invalid} aria-describedby={describedBy} oninput={type} />
	{#if options.length}
		<Select
			value={options.includes(selection) ? selection : ""}
			items={options.map((option) => ({ value: option, label: option }))}
			onValueChange={(next: string) => { if (next && options.includes(next)) (onPick ?? onChange)(next); }}
		>
			<SelectTrigger ariaLabel={`Choose ${label}`} aria-invalid={invalid} aria-describedby={describedBy} />
			<SelectContent align="end">
				<SelectGroup>
					{#each options as option (option)}
						<SelectItem value={option}>{option}</SelectItem>
					{/each}
				</SelectGroup>
			</SelectContent>
		</Select>
	{/if}
</div>
