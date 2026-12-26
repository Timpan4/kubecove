<script lang="ts">
	import { Empty, EmptyDescription, EmptyHeader, EmptyTitle } from "@/components/ui/svelte";
	let { title, description }: { title: string; description: string } = $props();
</script>

<Empty class="min-h-[var(--kc-empty-height)] border border-dashed">
	<EmptyHeader>
		<EmptyTitle>{title}</EmptyTitle>
		<EmptyDescription>{description}</EmptyDescription>
	</EmptyHeader>
</Empty>
