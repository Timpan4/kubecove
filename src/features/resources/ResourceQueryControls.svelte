<script lang="ts">
	import { Button } from "@/components/ui/svelte";
	import { type QueryField, replaceQueryTerm, type ResourceQuery, termText } from "./resourceQuery";

	let { query, search = $bindable() }: { query: ResourceQuery; search: string } = $props();

	const presets: { field: QueryField; title: string; options: [label: string, term: string | null][] }[] = [
		{ field: "restarts", title: "Restarts", options: [["Any", null], ["1 or more", "restarts>=1"], ["3 or more", "restarts>=3"], ["10 or more", "restarts>=10"]] },
		{ field: "age", title: "Age", options: [["Any", null], ["Under 1h", "age<1h"], ["Under 24h", "age<24h"], ["Over 7d", "age>7d"]] },
	];
	function active(field: QueryField, term: string | null): boolean {
		// With a mistake in the search no filter is parsed, so no choice is known to be active.
		if (query.error) return false;
		const typed = query.terms.filter((candidate) => candidate.field === field).map(termText);
		return term === null ? typed.length === 0 : typed.length === 1 && typed[0] === term;
	}
</script>

{#each presets as { field, title, options } (field)}
	<div role="group" aria-label={`${title} filter`} class="flex flex-wrap items-center gap-1 text-[0.6875rem]">
		<span class="font-semibold text-foreground">{title}</span>
		{#each options as [label, term] (label)}
			<Button
				class="h-[var(--kc-preset)]" type="button" variant={active(field, term) ? "secondary" : "ghost"} size="xs"
				aria-label={`${title}: ${label}`} aria-pressed={active(field, term)}
				onclick={() => (search = replaceQueryTerm(search, field, term))}
			>{label}</Button>
		{/each}
	</div>
{/each}
<p class="basis-full text-[0.6875rem] text-muted-foreground">
	Restarts and Age filter rows that were already read. You can also type filters in the search box, such as <code>kind=Pod restarts&gt;=3 age&lt;2h</code>.
</p>
